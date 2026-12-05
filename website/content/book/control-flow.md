# Control flow

> if and else, loop, while and for, break and continue with labels and values.

## if

```oxeon,program
fn main() {
    let temperature = 31;
    if temperature > 30 {
        println!("hot");
    } else if temperature < 10 {
        println!("cold");
    } else {
        println!("fine");
    }
    let label = if temperature % 2 == 0 { 0 } else { 1 };
    println!("{label}");
}
```

```text,output
hot
1
```

The condition must be a `bool`; there's no "truthy" number. `if` is an expression, so both branches of a value-producing `if` have the same type.

## loop

`loop` repeats until `break`. `break value` makes the loop an expression with that value:

```oxeon,program
fn main() {
    let mut n = 27;
    let mut steps = 0;
    let steps_to_one = loop {
        if n == 1 {
            break steps;
        }
        n = if n % 2 == 0 { n / 2 } else { 3 * n + 1 };
        steps += 1;
    };
    println!("{steps_to_one}");
}
```

```text,output
111
```

## while

```oxeon,program
fn main() {
    let mut n = 1;
    while n < 1000 {
        n *= 3;
    }
    println!("{n}");
}
```

```text,output
2187
```

## for

`for` goes through a range, a `Vec`, or any other iterator (see [Closures and iterators](/book/closures-and-iterators/)). `a..b` counts from `a` up to, not including, `b`; `a..=b` includes `b`.

```oxeon,program
fn main() {
    let mut sum = 0;
    for i in 1..=10 {
        sum += i;
    }
    println!("{sum}");
    for i in (0..3).rev() {
        println!("{i}...");
    }
    println!("liftoff");
}
```

```text,output
55
2...
1...
0...
liftoff
```

## break and continue

`continue` skips to the next round. A label (`'name:`) on a loop lets `break` or `continue` leave an outer loop:

```oxeon,program
fn main() {
    let mut found = (0, 0);
    'search: for a in 1..20 {
        for b in a..20 {
            if a * b == 36 && b - a == 5 {
                found = (a, b);
                break 'search;
            }
            if b > 12 {
                continue 'search;
            }
        }
    }
    println!("{} x {}", found.0, found.1);
}
```

```text,output
4 x 9
```

A label on a block makes `break 'label value` leave the block early, with that value; reaching its end gives the block's own:

```oxeon,program
fn main() {
    let words = ["pear", "fig", "banana"];
    let first_long = 'find: {
        for w in words {
            if w.len() > 4 {
                break 'find w;
            }
        }
        "none"
    };
    println!("{first_long}");
}
```

```text,output
banana
```

`match`, which picks a branch by the shape of a value, gets its own chapter: [Enums and match](/book/enums-and-match/).
