//! `cacheKey` from `src/lib/lookup-cache.ts` against
//! `src-tauri/src/lookup_cache.rs`.

mod golden_support;

use golden_support::check;
use pullbox_lib::lookup_cache as lc;
use serde_json::Value;

/// The TypeScript takes a field of `unknown` and tests `typeof !== "string"`,
/// so a number counts as absent. Rust takes an `Option<&str>`, which cannot
/// hold a number, so that refusal lives here — and it is written as a refusal
/// rather than a coercion on purpose, since reading `42` as `"42"` would pass
/// the golden while changing what the cache keys on.
fn field<'a>(query: &'a Value, name: &str) -> Option<&'a str> {
    query.get(name)?.as_str()
}

#[test]
fn matches_the_typescript_goldens() {
    check(
        include_str!("../../tests/golden/expected/lookup-cache.json"),
        |name, args| {
            let first = args.first().cloned().unwrap_or(Value::Null);
            match name {
                "cacheKey" => serde_json::to_value(lc::cache_key(
                    field(&first, "track"),
                    field(&first, "artist"),
                ))
                .unwrap(),
                other => panic!("golden names {other}, which the port does not implement"),
            }
        },
    );
}
