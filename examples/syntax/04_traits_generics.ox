// Traits, generics, associated types and trait objects.

pub trait Damageable {
    fn health(&self) -> f32;
    fn apply_damage(&mut self, amount: f32);

    // Default method.
    fn is_dead(&self) -> bool {
        self.health() <= 0.0
    }
}

pub trait Container {
    type Item;
    fn get(&self, index: usize) -> Option<&Self::Item>;
}

struct Stack<T> {
    items: Vec<T>,
}

impl<T> Container for Stack<T> {
    type Item = T;

    fn get(&self, index: usize) -> Option<&T> {
        self.items.get(index)
    }
}

// Bounds inline and in `where` clauses. Generics are monomorphized.
fn largest<T: PartialOrd + Copy>(values: &[T]) -> T {
    let mut best = values[0];
    for &v in values {
        if v > best {
            best = v;
        }
    }
    best
}

fn print_all<C>(container: &C, len: usize)
where
    C: Container,
    C::Item: core::fmt::Debug,
{
    for i in 0..len {
        if let Some(item) = container.get(i) {}
    }
}

// `impl Trait` in argument and return position.
fn evens(limit: u32) -> impl Iterator<Item = u32> {
    (0..limit).filter(|n| n % 2 == 0)
}

// `dyn Trait`: shared code through a vtable.
fn hit_all(targets: &mut [Box<dyn Damageable>], amount: f32) {
    for target in targets.iter_mut() {
        target.apply_damage(amount);
    }
}

// Generic impls and trait inheritance.
pub trait Named {
    fn name(&self) -> String;
}

pub trait Greeter: Named {
    fn greet(&self) -> String {
        format!("hello, {}", self.name())
    }
}

impl<T: Named> Greeter for T {}
