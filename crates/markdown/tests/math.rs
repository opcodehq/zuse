use zuse_markdown::mend::close_hanging;
use zuse_markdown::{Block, parse_full};

#[test]
fn parses_inline_dollar_and_paren_math() {
    let tree =
        parse_full(r"First $12$-Multiperfect ($\sigma(n) = 12n$) and \(a^2 + b^2 = c^2\) done.");
    let Block::Paragraph { runs } = &tree.blocks[0].block else {
        panic!("expected paragraph");
    };
    let math_runs: Vec<&str> = runs
        .iter()
        .filter(|r| r.style.math)
        .map(|r| r.text.as_str())
        .collect();
    assert_eq!(math_runs, vec!["12", r"\sigma(n) = 12n", "a^2 + b^2 = c^2"]);
}

#[test]
fn parses_display_dollar_and_bracket_math_blocks() {
    let src = "Before\n\n$$\\sum_{i=1}^n i = \\frac{n(n+1)}{2}$$\n\n\\[\nE = mc^2\n\\]\n\nAfter";
    let tree = parse_full(src);
    assert_eq!(tree.blocks.len(), 4);
    assert!(matches!(&tree.blocks[0].block, Block::Paragraph { .. }));
    assert_eq!(
        tree.blocks[1].block,
        Block::Math {
            latex: r"\sum_{i=1}^n i = \frac{n(n+1)}{2}".into()
        }
    );
    assert_eq!(
        tree.blocks[2].block,
        Block::Math {
            latex: "E = mc^2".into()
        }
    );
    assert!(matches!(&tree.blocks[3].block, Block::Paragraph { .. }));
}

#[test]
fn currency_stays_plain_text_and_code_stays_literal() {
    for src in [
        "It costs $5 or $10.",
        "Range is $5-$10 per month.",
        "Code `$x^2$` and `\\(y\\)` stay literal.",
    ] {
        let tree = parse_full(src);
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!("expected paragraph for {src}");
        };
        assert!(
            runs.iter().all(|r| !r.style.math),
            "unexpected math in {src:?}: {runs:#?}"
        );
    }
}

#[test]
fn latex_delimiter_rewrite_preserves_top_level_ranges() {
    let src = "Use \\(x + 1\\) here.\n\nSecond paragraph.\n";
    let tree = parse_full(src);
    assert_eq!(tree.blocks.len(), 2);
    assert_eq!(
        &src[tree.blocks[0].range.clone()],
        "Use \\(x + 1\\) here.\n"
    );
    assert_eq!(&src[tree.blocks[1].range.clone()], "Second paragraph.\n");
}

#[test]
fn math_spans_shield_stars_and_underscores_in_mend() {
    assert_eq!(close_hanging(r"$\sigma^*(p^k) = 1 + p^k$"), None);
    assert_eq!(close_hanging(r"Cycles $s(n_1) = n_2, s(n_2) = n_3$"), None);
    assert_eq!(close_hanging(r"Inline \(a_1 * b_2\)"), None);
    assert_eq!(
        close_hanging(r"**bold $\sigma^*(p^k)$").as_deref(),
        Some(r"**bold $\sigma^*(p^k)$**")
    );
}
