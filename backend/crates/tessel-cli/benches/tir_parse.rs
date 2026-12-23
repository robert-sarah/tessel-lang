use criterion::criterion_group;
fn bench_noop() {}
criterion_group!(benches, bench_noop);
criterion_main!(benches);
