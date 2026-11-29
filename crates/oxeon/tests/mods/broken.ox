fn broken(mut q: Query<&mut Health>) {
    for mut hp in &mut q {
        hp.0 += true;
    }
}
