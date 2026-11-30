# A dice game

> A first real program: random numbers, variables, loops and functions, before the chapters that explain each one.

This chapter writes a small program without explaining every detail: the following chapters do that. The game: roll two dice until they show a double, counting the rolls.

## Rolling a die

```oxeon,program seed=1
fn main() {
    let die: u32 = rand::random_range(1..=6);
    println!("You rolled {die}");
}
```

```text,output
You rolled 6
```

`let die: u32 = ..` makes a variable named `die`, holding a `u32`: an unsigned 32-bit integer. `rand::random_range(1..=6)` picks a number from 1 to 6, both included. `{die}` in the format string prints the variable.

The number is random, so your run prints whatever it rolled. This chapter's runs use a fixed seed for the random numbers, so they print the same numbers every time; `oxeon run --seed 1` does that too.

## Rolling until a double

```oxeon,program seed=1
fn roll() -> u32 {
    rand::random_range(1..=6)
}

fn main() {
    let mut rolls = 0;
    loop {
        let a = roll();
        let b = roll();
        rolls += 1;
        println!("{a} and {b}");
        if a == b {
            break;
        }
    }
    println!("A double after {rolls} rolls!");
}
```

```text,output
6 and 2
1 and 6
4 and 3
4 and 4
A double after 4 rolls!
```

A few new things:

- `fn roll() -> u32` is a function that returns a `u32`. Its last expression, with no `;` after it, is what it returns.
- `let mut rolls = 0;` makes a variable that can change (`mut`). Variables can't change unless they say so.
- `loop { .. }` repeats forever, until `break` leaves it.
- `if a == b { .. }` runs its block when the condition is true.

## Counting the rolls

Let's roll a thousand times and count how often each total comes up, keeping the counts in a `Vec`, a list that grows:

```oxeon,program seed=1
fn roll() -> u32 {
    rand::random_range(1..=6)
}

fn main() {
    // How many times each total, 2 to 12, came up (index 0 and 1 unused).
    let mut counts = vec![0; 13];
    for _ in 0..1000 {
        let total = roll() + roll();
        counts[total as usize] += 1;
    }
    let mut best = 2;
    for total in 2..13 {
        if counts[total] > counts[best] {
            best = total;
        }
    }
    println!("Most common total: {best}");
    let sevens = counts[7];
    println!("Sevens: {sevens} of 1000");
}
```

```text,output
Most common total: 7
Sevens: 149 of 1000
```

`vec![0; 13]` is a list of thirteen zeros. `for total in 2..13` runs its body with `total` set to 2, 3, and so on up to 12. `counts[total]` reads an element, and `total as usize` converts the total to the type indexes are.

Seven comes up most, as it should: there are six ways to roll a seven, and only one way to roll a two.

That's a complete program, using most of what the next chapters explain: variables and their types, functions, control flow, and collections.
