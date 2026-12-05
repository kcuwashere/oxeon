fn main() {
    let mut words = vec!["a", "b", "c"];
    let first_two = &words[..2];
    words.clear();
    println!("{:?}", first_two);
}
