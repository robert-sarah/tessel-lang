# Tutorial 11 — Compiling to the GPU

Change the schedule: `schedule blur = GPU { tile: (32, 32), shared: true, target: vulkan, boundary: clamp }`. Then `tesselc build examples/gpu_blur.tes --target=vulkan -o build/gpu_blur` (.spv), `--target=cuda` (.ptx), `--target=metal` (.metal). Validate: `python3 backend/tests/validate_spirv.py build/gpu_blur.spv`. Full demo: `bash docs/demo-gpu.sh`.
