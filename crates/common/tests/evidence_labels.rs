//! The evidence labels in `docs/research/*.md` and `docs/protocol-1.1.md`, for two mistakes
//! `docs/research/README.md` forbids: one label over a whole section, one clause with both.
//!
//! A reader still has to check:
//! - a VERIFIED order or branch condition without an address range, or from another game's source;
//! - a claim without a label;
//! - a document-level default, which holds only where every exception is labelled;
//! - whether a VERIFIED claim is true.

use std::path::PathBuf;

/// Every `docs/research/*.md`, sorted, then `docs/protocol-1.1.md`, read from
/// the repo the crate sits in.
fn research_docs() -> Vec<(String, String)> {
    let dir = PathBuf::from(vcod_common::manifest_dir!()).join("../../docs/research");
    let mut docs: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {p:?}: {e}"));
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, text)
        })
        .collect();
    docs.sort();
    assert!(!docs.is_empty(), "no research docs under {}", dir.display());
    let wire = dir.join("../protocol-1.1.md");
    let text = std::fs::read_to_string(&wire).unwrap_or_else(|e| panic!("read {wire:?}: {e}"));
    docs.push(("protocol-1.1.md".into(), text));
    docs
}

/// The places a rule finds, as (one-based line, excerpt).
type Hits = Vec<(usize, String)>;

/// What is wrong, and what finds it.
type Rule = (&'static str, fn(&str) -> Hits);

const RULES: [Rule; 4] = [
    ("a label over a whole section, label each claim", blankets),
    ("both labels in one clause, split it", both_labels),
    ("a label in a heading, label each claim", labelled_headings),
    (
        "one VERIFIED opens the section, label each claim",
        lone_verified_openers,
    ),
];

/// `text` cut into (byte offset, clause) at a sentence end, a table cell wall or a blank line.
/// The dot in `spawn.rs` or `0.5` ends no clause.
fn clauses(text: &str) -> Vec<(usize, &str)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..bytes.len() {
        let ends_here = match bytes[i] {
            b'.' | b';' | b'!' | b'?' => bytes.get(i + 1).is_none_or(u8::is_ascii_whitespace),
            b'|' => true,
            b'\n' => bytes.get(i + 1) == Some(&b'\n'),
            _ => false,
        };
        if ends_here {
            out.push((start, &text[start..=i]));
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push((start, &text[start..]));
    }
    out
}

/// The start of `s` on one line.
fn excerpt(s: &str) -> String {
    let flat: Vec<&str> = s.split_whitespace().collect();
    flat.join(" ").chars().take(120).collect()
}

/// `UNVERIFIED` is a label of its own.
fn has_verified(s: &str) -> bool {
    s.match_indices("VERIFIED")
        .any(|(i, _)| !s[..i].ends_with("UN"))
}

/// Labels that cover more than the one table or list they lead (`docs/research/README.md`).
const BLANKETS: [&str; 6] = [
    "VERIFIED throughout",
    "INFERRED throughout",
    " below is VERIFIED",
    " below is INFERRED",
    "verything here is VERIFIED",
    "verything here is INFERRED",
];

/// With a label in the same clause, these make a default with exceptions.
const ESCAPES: [&str; 5] = [
    "unless marked",
    "unless labelled",
    "unless noted",
    "unless a step says",
    "except where",
];

/// With a label in the same clause, these cover every claim around it.
const EVERY: [&str; 5] = [
    "all VERIFIED",
    "all INFERRED",
    "Every result",
    "Every claim",
    "Each bullet is",
];

/// A lead-in for one list reads "each VERIFIED", which is allowed.
fn is_blanket(clause: &str) -> bool {
    let has = |phrases: &[&str]| phrases.iter().any(|p| clause.contains(p));
    let labelled = has_verified(clause) || clause.contains("INFERRED");
    has(&BLANKETS) || labelled && (has(&ESCAPES) || has(&EVERY))
}

fn clause_hits(text: &str, from: usize, wrong: fn(&str) -> bool) -> Hits {
    clauses(&text[from..])
        .into_iter()
        .filter(|(_, c)| wrong(c))
        .map(|(i, c)| {
            let at = from + i + c.len() - c.trim_start().len();
            (text[..at].matches('\n').count() + 1, excerpt(c))
        })
        .collect()
}

/// Past the first `## ` heading: a document-level default may stand above it.
fn blankets(text: &str) -> Hits {
    let header = if text.starts_with("## ") {
        0
    } else {
        text.find("\n## ").unwrap_or(text.len())
    };
    clause_hits(text, header, is_blanket)
}

fn both_labels(text: &str) -> Hits {
    clause_hits(text, 0, |c| has_verified(c) && c.contains("INFERRED"))
}

/// The sections of `text` as (heading line, one-based line of the heading,
/// body), a section running to the next heading of any level.
fn sections(text: &str) -> Vec<(&str, usize, String)> {
    let mut out: Vec<(&str, usize, String)> = Vec::new();
    let mut fence = false;
    for (n, line) in text.lines().enumerate() {
        if line.starts_with("```") {
            fence = !fence;
        }
        if !fence && line.starts_with('#') && line.trim_start_matches('#').starts_with(' ') {
            out.push((line, n + 1, String::new()));
        } else if let Some(last) = out.last_mut() {
            last.2.push_str(line);
            last.2.push('\n');
        }
    }
    out
}

fn labelled_headings(text: &str) -> Hits {
    sections(text)
        .into_iter()
        .filter(|(h, ..)| has_verified(h) || h.contains("INFERRED"))
        .map(|(h, n, _)| (n, excerpt(h)))
        .collect()
}

/// Bytes. A shorter body is one claim under one label.
const LONE_LABEL_MIN_BODY: usize = 400;

/// Sections that are one table or one decompiled function, whose one label names its source.
const ONE_SOURCE_SECTIONS: [&str; 5] = [
    "### 5a. Impacts and explosions: `fx/*.csv`",
    "### 7.4 `objective_position` detaches",
    "### 1.5 The offhand throw",
    "### While deployed",
    "### 6.9 Open: what clears the ads pose",
];

fn lone_verified_openers(text: &str) -> Hits {
    sections(text)
        .into_iter()
        .filter(|(_, _, body)| {
            let first = body.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            let first = first.trim_start_matches(['`', '*', ' ']);
            let labels = body.matches("VERIFIED").count() + body.matches("INFERRED").count()
                - body.matches("UNVERIFIED").count();
            first.starts_with("VERIFIED") && labels <= 1 && body.len() >= LONE_LABEL_MIN_BODY
        })
        .filter(|(h, ..)| !ONE_SOURCE_SECTIONS.contains(h))
        .map(|(h, n, _)| (n, excerpt(h)))
        .collect()
}

#[test]
fn every_claim_carries_its_own_label() {
    let mut hits = Vec::new();
    for (name, text) in research_docs() {
        for (wrong, find) in RULES {
            hits.extend(
                find(&text)
                    .iter()
                    .map(|(n, s)| format!("{name}:{n}: {wrong}: {s}")),
            );
        }
    }
    assert!(hits.is_empty(), "{}", hits.join("\n"));
}

#[test]
fn each_rule_hits_its_mistake_and_passes_the_allowed_form() {
    let long = "x".repeat(LONE_LABEL_MIN_BODY);
    // For each of RULES: the mistakes, how many, the allowed form.
    let samples: [(&str, usize, &str); 4] = [
        (
            "## 1. A\n\nEvery number below is VERIFIED.\n\nStores (VERIFIED unless marked):\n\n\
             They show, all VERIFIED:\n\nEvery result in this section is VERIFIED.\n",
            4,
            "# T\n\nAll here is VERIFIED unless marked.\n\n## 1. A\n\nStores, each VERIFIED:\n",
        ),
        (
            "VERIFIED, read in `spawn.rs`, so INFERRED for the order.",
            1,
            "UNVERIFIED, and INFERRED for the link; VERIFIED that the bit is set.",
        ),
        (
            "## 3. Name, VERIFIED\n\ntext\n",
            1,
            "## 3. Name\n\nVERIFIED x.\n",
        ),
        (
            &format!("## 1. A\n\n`VERIFIED`. Per-row defaults. {long}\n"),
            1,
            &format!("## 1. A\n\nVERIFIED x. INFERRED y. {long}\n"),
        ),
    ];
    for ((wrong, find), (mistakes, n, allowed)) in RULES.into_iter().zip(samples) {
        assert_eq!(find(mistakes).len(), n, "{wrong}");
        assert_eq!(find(allowed), [], "{wrong}");
    }
}
