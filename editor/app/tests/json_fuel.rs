//! The fuel the `editor` library's JSON costs a plugin: a long
//! `world.entities` response must parse within a budget, so a plugin
//! listing a big world isn't stopped for its fuel.

use oxeon_runtime::{Runtime, RuntimeConfig};

/// The rows of a `world.entities` response for `n` entities, as the core
/// writes them: every third with an `id`, every other with a `name`, four
/// of each five with a `parent`.
fn entities(n: u64) -> String {
    let base = 1u64 << 32;
    let rows: Vec<String> = (0..n)
        .map(|i| {
            let mut row = format!("{{\"entity\":{},\"display\":\"{i}v1\"", base + i);
            if i % 3 == 0 {
                row.push_str(&format!(",\"id\":\"ent-{i:05}\""));
            }
            if i % 2 == 0 {
                row.push_str(&format!(",\"name\":\"Entity number {i}\""));
            }
            if i % 5 != 0 {
                row.push_str(&format!(",\"parent\":{}", base + i / 5 * 5));
            }
            row.push('}');
            row
        })
        .collect();
    format!(
        "{{\"ok\":{{\"rows\":[{}],\"truncated\":0}}}}",
        rows.join(",")
    )
}

/// The fuel `main` used, run with `budget`; it fails past the budget.
fn fuel_used(src: &str, budget: u64) -> u64 {
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
    let rt = Runtime::new(RuntimeConfig {
        fuel_per_instance: budget,
        ..RuntimeConfig::default()
    })
    .unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    let result = instance.call("main", &[]);
    let used = budget - instance.remaining_fuel();
    assert!(result.is_ok(), "{result:?} (fuel used: {used})");
    used
}

/// `world.entities`' longest page, `MAX_PAGE` rows, parses within one call's
/// fuel (`FUEL_PER_CALL`), with room left to use them: 5.9 million of 10.
#[test]
fn a_page_parses_within_one_calls_fuel() {
    use oxeon_editor::MAX_PAGE;
    let library = oxeon_editor_app::LIBRARY;
    let json = &library[library.find("pub mod json {").unwrap()..];
    let text = entities(MAX_PAGE as u64);
    let src = format!(
        r###"{json}

const TEXT: &str = r##"{text}"##;

fn main() {{
    let v = json::parse(TEXT).unwrap();
    assert_eq!(v.get("ok").unwrap().get("rows").unwrap().len(), {MAX_PAGE});
}}
"###
    );
    let used = fuel_used(&src, oxeon_editor_app::FUEL_PER_CALL);
    eprintln!("fuel used: {used}");
    assert!(used < oxeon_editor_app::FUEL_PER_CALL * 7 / 10, "{used}");
}

/// 1,000 rows (75 KB) parse within 15 million fuel: 11.9 million now, 23.1
/// million before moves through temporaries were collapsed in MIR, 59.0
/// million before the parser was rewritten for fuel. (A plugin's call gets
/// 10 million: about 800 rows parse in one, so `world.entities` gives
/// pages of `MAX_PAGE`.)
#[test]
fn a_thousand_rows_parse_within_the_budget() {
    let library = oxeon_editor_app::LIBRARY;
    let json = &library[library.find("pub mod json {").unwrap()..];
    let text = entities(1000);
    assert!(text.len() > 70_000, "{}", text.len());
    let src = format!(
        r###"{json}

const TEXT: &str = r##"{text}"##;

fn main() {{
    let v = json::parse(TEXT).unwrap();
    let rows = v.get("ok").unwrap().get("rows").unwrap();
    assert_eq!(rows.len(), 1000);
    let first = rows.at(0).unwrap();
    assert_eq!(first.get("entity").and_then(|e| e.as_u64()), Some(1u64 << 32));
    assert_eq!(first.get("id").and_then(|i| i.as_str()), Some("ent-00000"));
    let last = rows.at(999).unwrap();
    assert_eq!(last.get("display").and_then(|d| d.as_str()), Some("999v1"));
    assert_eq!(last.get("parent").and_then(|p| p.as_u64()), Some((1u64 << 32) + 995));
    assert!(last.get("name").is_none());
}}
"###
    );
    let used = fuel_used(&src, 15_000_000);
    eprintln!("fuel used: {used}");
}
