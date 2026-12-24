//! Files that people and agents write are often half right. Whatever the damage, lifting must not
//! panic, and what it understood must stay: the SysML it writes says the same when it is read again.
//!
//! `DAMAGE_SECONDS` runs it longer (CI: a minute), `DAMAGE_SEED` with other damage. `DAMAGE_KEEP` is a
//! directory for the files that fail, and for the last one tried, should the test not come back.

use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sysml_lift::{generate_rust_dsl, lift_sysml_source};

fn sysml_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sysml_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "sysml") {
            found.push(path);
        }
    }
}

/// Words, runs of blanks, and every other character by itself.
fn tokens(text: &str) -> Vec<&str> {
    let kind = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    let mut found = Vec::new();
    let mut start = 0;
    for ((_, a), (i, b)) in text.char_indices().zip(text.char_indices().skip(1)) {
        if kind(a) != kind(b) || kind(a) == 2 {
            found.push(&text[start..i]);
            start = i;
        }
    }
    found.push(&text[start..]);
    found
}

struct Random(u64);

impl Random {
    /// A number below `n` (xorshift).
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    /// Up to four times: a token lost, doubled or exchanged, or some in a row lost.
    fn damage(&mut self, tokens: &mut Vec<&str>) {
        for _ in 0..1 + self.below(4) {
            let i = self.below(tokens.len());
            match self.below(4) {
                0 => drop(tokens.remove(i)),
                1 => tokens.insert(i, tokens[i]),
                2 => {
                    let other = self.below(tokens.len());
                    tokens.swap(i, other);
                }
                _ => {
                    let end = (i + 1 + self.below(12)).min(tokens.len());
                    tokens.drain(i..end);
                }
            }
            if tokens.is_empty() {
                return;
            }
        }
    }
}

/// The first line that the second reading changes, as it was and as it became.
fn unstable(source: &str) -> Option<(String, String)> {
    let model = lift_sysml_source("m.sysml", source).model;
    let _ = generate_rust_dsl(&model, &Default::default());
    let first = sysml_emit::emit_model(&model);
    let second = sysml_emit::emit_model(&lift_sysml_source("m.sysml", &first).model);
    let mut lines = first
        .lines()
        .chain(["<end>"])
        .zip(second.lines().chain(["<end>"]));
    let (a, b) = lines.find(|(a, b)| a != b)?;
    Some((a.trim().to_string(), b.trim().to_string()))
}

/// What the random test found, once each.
#[test]
fn known_damage() {
    for source in [
        // Read for ever.
        "part def P { attribute x : Real\ndefined = 1; }",
        "attribute x : Real\ndefined = 1;",
        // Written as a lone `;`.
        "part def P { attribute t : Real { : } : }",
        // Names without a name.
        "action def A { then first start; then action a; }",
        "action def A { action ''; first start; then action ''; }",
        // Escapes that grew with each reading, and brackets that hold no unit.
        "part def P { attribute p : Real default 1.0 ['a \\' b\\n\"c\"']; }",
        "part def P { attribute p : Real default 1.0 [{@A::'B'{role = \"x\";}}]; }",
        "part def P { attribute p : Real = 1.0 ['km\n:> A'::'B = 2 [m]; attribute q = 1']; }",
        "part def P { attribute p : Real = 45 ['/']; attribute q : Real = 1 ['(']; attribute r : Real = 1 [')']; }",
        "package P { attribute p : Real = 1.0 [\"::\"]; }",
        "requirement def R { @SafetyGoal { asil = \"-\"ASIL_D\"\"; safeState = \"\"a\"\"; } }",
        "calc def C { @LawMetadata::RateOf { feature = \"\"A::b; }\"; } }",
        "part def P { part[5] :>> engines = (engine1, ); }",
        "calc def C { in x : Real; return r : Real = -(-x); }",
    ] {
        assert_eq!(unstable(source), None, "{source}");
    }
}

#[test]
fn damaged_files_are_read_without_panic_and_without_change() {
    let env = |name: &str, default: u64| match std::env::var(name) {
        Ok(value) => value.parse().unwrap(),
        Err(_) => default,
    };
    let (seconds, seed) = (
        env("DAMAGE_SECONDS", 5),
        env("DAMAGE_SEED", 88172645463325252),
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["golden", "tests/fixtures"] {
        sysml_files(&root.join(dir), &mut files);
    }
    files.sort();
    let texts: Vec<String> = files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .collect();
    let texts: Vec<_> = texts
        .iter()
        .map(|t| tokens(t))
        .filter(|t| t.len() < 9000)
        .collect();
    assert!(texts.len() > 20);

    let (mut random, start) = (Random(seed.max(1)), Instant::now());
    let (mut count, mut bad) = (0, 0);
    let keep = std::env::var("DAMAGE_KEEP").ok();
    while start.elapsed() < Duration::from_secs(seconds) {
        let mut damaged = texts[random.below(texts.len())].clone();
        random.damage(&mut damaged);
        let source = damaged.concat();
        count += 1;
        let write = |name: String| {
            keep.iter()
                .for_each(|dir| std::fs::write(format!("{dir}/{name}.sysml"), &source).unwrap())
        };
        write("last".into());
        let problem = match catch_unwind(|| unstable(&source)) {
            Ok(None) => continue,
            Ok(Some((a, b))) => format!("`{a}` became `{b}`"),
            Err(_) => "panic".to_string(),
        };
        bad += 1;
        println!("{problem}");
        write(bad.to_string());
    }
    println!("{count} damaged files, {bad} not stable");
    assert_eq!(bad, 0);
}
