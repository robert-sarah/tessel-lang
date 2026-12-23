#!/usr/bin/env python3
"""SPIR-V structural validator (Tessel Phase 3).

Parses a .spv file and checks:
  - header: magic 0x07230203, version 1.x, bound, schema 0;
  - each instruction: word count (bits 16-31 of word 0) consistent with the
    real length, no overflow outside the module;
  - function structure: OpFunction ... OpLabel ... termination ...
    OpFunctionEnd, no unterminated block;
  - ids: unique result ids, < bound, referenced after definition (except
    control-flow forward refs and annotations);
  - OpEntryPoint references a defined function.

Usage: python3 validate_spirv.py file.spv [file2.spv ...]
"""
import struct
import sys

MAGIC = 0x07230203

OP_SOURCE = 3
OP_NAME = 5
OP_MEMORY_MODEL = 14
OP_ENTRY_POINT = 15
OP_EXECUTION_MODE = 16
OP_CAPABILITY = 17
OP_TYPE_VOID = 19
OP_TYPE_BOOL = 20
OP_TYPE_INT = 21
OP_TYPE_FLOAT = 22
OP_TYPE_VECTOR = 23
OP_TYPE_ARRAY = 28
OP_TYPE_RUNTIME_ARRAY = 29
OP_TYPE_STRUCT = 30
OP_TYPE_POINTER = 32
OP_TYPE_FUNCTION = 33
OP_CONSTANT_TRUE = 41
OP_CONSTANT = 43
OP_FUNCTION = 54
OP_FUNCTION_END = 56
OP_VARIABLE = 59
OP_LOAD = 61
OP_STORE = 62
OP_ACCESS_CHAIN = 65
OP_DECORATE = 71
OP_MEMBER_DECORATE = 72
OP_BITCAST = 124
OP_SNEGATE = 126
OP_FNEGATE = 127
OP_IADD = 128
OP_FADD = 129
OP_ISUB = 130
OP_FSUB = 131
OP_IMUL = 132
OP_FMUL = 133
OP_SDIV = 135
OP_FDIV = 136
OP_SREM = 138
OP_COMPOSITE_EXTRACT = 81
OP_COMPOSITE_CONSTRUCT = 80
OP_LOGICAL_OR = 166
OP_LOGICAL_AND = 167
OP_LOGICAL_NOT = 168
OP_SELECT = 169
OP_I_EQUAL = 170
OP_S_GREATER_THAN = 173
OP_S_GREATER_THAN_EQUAL = 175
OP_S_LESS_THAN = 177
OP_S_LESS_THAN_EQUAL = 179
OP_CONTROL_BARRIER = 224
OP_SELECTION_MERGE = 247
OP_LABEL = 248
OP_BRANCH = 249
OP_BRANCH_CONDITIONAL = 250
OP_RETURN = 253

FORWARD_ALLOWED = {
    OP_BRANCH, OP_BRANCH_CONDITIONAL, OP_SELECTION_MERGE, OP_ENTRY_POINT,
    OP_EXECUTION_MODE, OP_NAME, OP_DECORATE, OP_MEMBER_DECORATE,
}

TYPED_RES_AT_1 = {
    OP_CONSTANT, OP_CONSTANT_TRUE, OP_FUNCTION, OP_VARIABLE, OP_LOAD,
    OP_ACCESS_CHAIN, OP_SELECT, OP_I_EQUAL, OP_S_LESS_THAN,
    OP_S_GREATER_THAN, OP_S_GREATER_THAN_EQUAL, OP_S_LESS_THAN_EQUAL,
    OP_LOGICAL_AND, OP_LOGICAL_OR, OP_LOGICAL_NOT, OP_BITCAST, OP_IADD,
    OP_FADD, OP_ISUB, OP_FSUB, OP_IMUL, OP_FMUL, OP_SDIV, OP_FDIV, OP_SREM,
    OP_SNEGATE, OP_FNEGATE, OP_COMPOSITE_EXTRACT, OP_COMPOSITE_CONSTRUCT,
}
TYPE_RES_AT_0 = {
    OP_TYPE_VOID, OP_TYPE_BOOL, OP_TYPE_INT, OP_TYPE_FLOAT, OP_TYPE_VECTOR,
    OP_TYPE_ARRAY, OP_TYPE_RUNTIME_ARRAY, OP_TYPE_STRUCT, OP_TYPE_POINTER,
    OP_TYPE_FUNCTION, OP_LABEL,
}
RES_POSITION = {}
for op in TYPE_RES_AT_0:
    RES_POSITION[op] = 0
for op in TYPED_RES_AT_1:
    RES_POSITION[op] = 1


def id_positions(op, n):
    """positions of the operands that are ids (0 = after the opcode)"""
    all_but = lambda skip: [k for k in range(n) if k not in skip]
    if op in (OP_TYPE_VOID, OP_TYPE_BOOL, OP_TYPE_INT, OP_TYPE_FLOAT):
        return [0]
    if op in (OP_TYPE_VECTOR, OP_TYPE_ARRAY, OP_TYPE_RUNTIME_ARRAY):
        return [0, 1]
    if op in (OP_TYPE_STRUCT, OP_TYPE_FUNCTION, OP_COMPOSITE_CONSTRUCT):
        return all_but([])
    if op == OP_TYPE_POINTER:
        return [0, 2]
    if op == OP_CONSTANT:
        return [0]
    if op == OP_FUNCTION:
        return [0, 3]
    if op == OP_VARIABLE:
        return [0]
    if op == OP_LOAD:
        return [0, 2]
    if op == OP_STORE:
        return [0, 1]
    if op == OP_ACCESS_CHAIN:
        return all_but([1])
    if op == OP_BITCAST:
        return [0, 2]
    if op in (OP_SELECT, OP_I_EQUAL, OP_S_LESS_THAN, OP_S_GREATER_THAN,
              OP_S_GREATER_THAN_EQUAL, OP_S_LESS_THAN_EQUAL, OP_LOGICAL_AND,
              OP_LOGICAL_OR, OP_LOGICAL_NOT, OP_IADD, OP_FADD,
              OP_ISUB, OP_FSUB, OP_IMUL, OP_FMUL, OP_SDIV, OP_FDIV, OP_SREM,
              OP_SNEGATE, OP_FNEGATE):
        return [0, 2, 3]
    if op == OP_COMPOSITE_EXTRACT:
        return [0, 2]
    if op in (OP_ENTRY_POINT,):
        return [1]
    if op in (OP_EXECUTION_MODE, OP_NAME, OP_DECORATE, OP_MEMBER_DECORATE):
        return [0]
    if op == OP_CONTROL_BARRIER:
        return []
    if op == OP_LABEL:
        return [0]
    if op == OP_BRANCH:
        return [0]
    if op == OP_BRANCH_CONDITIONAL:
        return [0, 1, 2]
    if op == OP_SELECTION_MERGE:
        return [0]
    return []


def validate(words):
    if len(words) < 5:
        return "module too short (< 5 words)"
    if words[0] != MAGIC:
        return "invalid magic: 0x%08x" % words[0]
    if (words[1] >> 16) != 1:
        return "invalid major version: 0x%08x" % words[1]
    bound = words[3]
    if words[4] != 0:
        return "schema != 0: %d" % words[4]
    defined = [False] * (bound + 1)
    entry_points = []
    in_function = False
    block_open = False
    saw_end = False
    i = 5
    n_inst = 0
    while i < len(words):
        w = words[i]
        wc = w >> 16
        op = w & 0xFFFF
        if wc == 0:
            return "zero word count at offset %d" % i
        end = i + wc
        if end > len(words):
            return "instruction offset %d overflows (wc=%d, end=%d > %d)" % (i, wc, end, len(words))
        body = words[i + 1:end]
        rpos = RES_POSITION.get(op)
        if op not in FORWARD_ALLOWED:
            for k in id_positions(op, len(body)):
                if rpos is not None and k == rpos:
                    continue
                if k >= len(body):
                    return "op %d: missing operand id %d" % (op, k)
                v = body[k]
                if v == 0 or v > bound:
                    return "op %d: id %d out of bound %d (offset %d)" % (op, v, bound, i)
                if not defined[v]:
                    return "id %d used before definition (op %d, offset %d)" % (v, op, i)
        else:
            for k in id_positions(op, len(body)):
                if k < len(body) and (body[k] == 0 or body[k] > bound):
                    return "op %d: id %d out of bound %d" % (op, body[k], bound)
        rp = RES_POSITION.get(op)
        if rp is not None:
            if rp >= len(body):
                return "op %d: missing result id" % op
            rid = body[rp]
            if rid == 0 or rid > bound:
                return "op %d: result id %d out of bound %d" % (op, rid, bound)
            if defined[rid]:
                return "id %d defined twice (offset %d)" % (rid, i)
            defined[rid] = True
        if op == OP_ENTRY_POINT:
            if len(body) < 3:
                return "OpEntryPoint too short"
            entry_points.append(body[1])
        elif op == OP_FUNCTION:
            if in_function:
                return "nested OpFunction"
            if block_open:
                return "unterminated block before OpFunction"
            in_function = True
        elif op == OP_LABEL:
            if not in_function:
                return "OpLabel outside a function"
            if block_open:
                return "unterminated block"
            block_open = True
        elif op in (OP_BRANCH, OP_BRANCH_CONDITIONAL, OP_RETURN):
            if not block_open:
                return "termination op %d outside a block" % op
            block_open = False
        elif op == OP_FUNCTION_END:
            if not in_function:
                return "OpFunctionEnd without OpFunction"
            if block_open:
                return "unterminated block before OpFunctionEnd"
            in_function = False
            saw_end = True
        i = end
        n_inst += 1
    if in_function:
        return "function not terminated (missing OpFunctionEnd)"
    if not saw_end:
        return "no complete function"
    for ep in entry_points:
        if ep > bound or not defined[ep]:
            return "OpEntryPoint references an undefined function (%d)" % ep
    return None


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        sys.exit(2)
    failures = 0
    for path in sys.argv[1:]:
        with open(path, "rb") as f:
            data = f.read()
        if len(data) % 4 != 0:
            print("%s : ERROR size not a multiple of 4 (%d bytes)" % (path, len(data)))
            failures += 1
            continue
        words = list(struct.unpack("<%dI" % (len(data) // 4), data))
        err = validate(words)
        if err is None:
            n_inst = 0
            j = 5
            while j < len(words):
                wc = words[j] >> 16
                j += wc if wc else 1
                n_inst += 1
            print("%s : OK — %d words (%d bytes), bound=%d, %d instructions" % (
                path, len(words), len(data), words[3], n_inst))
        else:
            print("%s : ERROR — %s" % (path, err))
            failures += 1
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
