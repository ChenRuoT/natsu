use super::*;

fn content(tree: &BlockTree) -> Vec<&Block> {
    tree.blocks.iter().map(|block| &block.block).collect()
}

#[test]
fn appends_and_display_repairs_match_full_parses_at_every_character() {
    let samples = [
        "Intro **bold** café.\n\nAnother *paragraph*.\n\nLast words.",
        "Intro\n\nHeading\n---\n\na | b\n-- | --\nc | d\n",
        "# heading\n\n- first\n\n  paragraph\n\n3. next\n\nend",
        "before\n\n> quote\ncontinued\n\n> second\n\nend",
        ">a\n|b\n>|-c\n\nend\n\nmore",
        "before\n\n```rust\nlet x = **literal**;\n```\n\ntext **open",
        "[docs][ref]\n\nfirst\n\nsecond\n\n[ref]: https://example.com\n",
        "[docs]\n\n> [docs]: https://example.com\n\nend",
        "first\n\nRead [the docs](https://example.com/path) and `code`.",
        "first\n\n<div>\nignored\n</div>\n\nlast paragraph",
        "a\n\n$$x^2$$\n\n- [x] task\n  - nested\n\nlast",
        "first\n\n![image](file.png)\n\n***\n\n    indented\n\nlast",
        "<a>\n```\n_\n\n---\n# \n3- # a```\n",
        "é|```\n$$x$$`>---\n`\n\n$$x$$",
        "_3[x]$$x$$[x]. - >\n- a",
    ];
    for source in samples {
        let mut parser = MarkdownParser::new();
        for end in (0..=source.len()).filter(|&at| source.is_char_boundary(at)) {
            let text = &source[..end];
            parser.set_text(text);
            assert_eq!(
                content(parser.tree()),
                content(&parse_full(text)),
                "canonical {text:?}"
            );
            assert_eq!(
                content(&parser.display_tree()),
                content(&parse_full(&mend_stream(text))),
                "display {text:?}"
            );
        }
        parser.set_text("replacement **open");
        assert_eq!(
            content(parser.tree()),
            content(&parse_full("replacement **open"))
        );
    }
}

#[test]
fn mixed_markdown_appends_preserve_canonical_and_display_semantics() {
    let pieces = [
        "a",
        "é",
        "\n",
        "\n\n",
        "- ",
        ">",
        "3",
        ". ",
        "**",
        "_",
        "`",
        "```\n",
        "# ",
        "---\n",
        "|",
        "[x]",
        "[r]: /url\n",
        "<a>",
        "$$x$$",
    ];
    let mut seed = 41u64;
    for _ in 0..150 {
        let mut source = String::new();
        let mut parser = MarkdownParser::new();
        for _ in 0..30 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            source.push_str(pieces[(seed as usize >> 16) % pieces.len()]);
            parser.set_text(&source);
            assert_eq!(
                content(parser.tree()),
                content(&parse_full(&source)),
                "{source:?}"
            );
            assert_eq!(
                content(&parser.display_tree()),
                content(&parse_full(&mend_stream(&source))),
                "display {source:?}"
            );
        }
    }
}

#[test]
fn stable_blocks_and_display_trees_are_reused_and_parse_work_stays_in_the_tail() {
    let mut parser = MarkdownParser::new();
    let mut text = String::new();
    for n in 0..400 {
        text.push_str(&format!("Paragraph {n} with **formatted** text.\n\n"));
        parser.set_text(&text);
        let display = parser.display_tree();
        let repeated = parser.display_tree();
        assert!(
            display
                .blocks
                .iter()
                .zip(&repeated.blocks)
                .all(|(a, b)| Arc::ptr_eq(a, b))
        );
    }
    assert!(
        parser.parsed_bytes < text.len() * 4,
        "{} bytes parsed for {} bytes of text",
        parser.parsed_bytes,
        text.len()
    );
    let first = parser.tree.blocks[0].clone();
    text.push_str("last");
    parser.set_text(&text);
    assert!(Arc::ptr_eq(&first, &parser.tree.blocks[0]));
    parser.finish_display();
    assert!(parser.full_display.is_none());
    assert!(parser.mender.repaired.is_empty());
    assert_eq!(parser.mender.finalized_source, 0);
}

#[test]
fn coding_stream_mends_and_parses_linearly_and_preserves_prefix_arc_identity() {
    let mut full = String::new();
    for i in 0..80 {
        full.push_str(&format!(
            "### Step {i}\nUse `Result<Option<Arc<T>>, E>` and **keep** `<T>` bounded:\n\n```rust\nfn step_{i}<T: Clone>(items: &[T]) -> Vec<T> {{\n    items.iter().cloned().collect()\n}}\n```\n\n- Check `x < y` in `step_{i}`\n- Verify <span>inline</span> stays safe\n\n"
        ));
    }

    let mut parser = MarkdownParser::new();
    let mut cursor = 0;
    let mut flushes = 0usize;
    let mut settled_prefix: Option<Vec<Arc<TopBlock>>> = None;

    while cursor < full.len() {
        let mut next = (cursor + 50).min(full.len());
        while !full.is_char_boundary(next) {
            next += 1;
        }
        cursor = next;
        flushes += 1;
        let slice = &full[..cursor];
        parser.set_text(slice);
        let display = parser.display_tree();
        // Repeated calls without edits must reuse cached pointers.
        let repeated = parser.display_tree();
        assert!(
            display
                .blocks
                .iter()
                .zip(&repeated.blocks)
                .all(|(a, b)| Arc::ptr_eq(a, b))
        );

        // Periodically verify exact parity against full-buffer mend_stream.
        if flushes % 25 == 0 || cursor == full.len() {
            assert_eq!(
                content(&display),
                content(&parse_full(&mend_stream(slice))),
                "display parity mismatch at byte {cursor}"
            );
        }

        // Once the first 8 blocks have settled well behind the active tail,
        // verify their Arc<TopBlock> pointers stay identical across every flush.
        if display.blocks.len() >= 14 {
            match &settled_prefix {
                None => {
                    settled_prefix = Some(display.blocks[..8].to_vec());
                }
                Some(expected) => {
                    for (idx, (old, current)) in expected.iter().zip(&display.blocks).enumerate() {
                        assert!(
                            Arc::ptr_eq(old, current),
                            "settled prefix block {idx} lost Arc::ptr_eq at byte {cursor}"
                        );
                    }
                }
            }
        }
    }

    assert!(settled_prefix.is_some());
    // Full-source repair on ~20 KB with 50 B flushes would mend ~4 MB (>200x).
    // Incremental mending and tail-only display parsing must stay linear.
    assert!(
        parser.mender.mended_bytes < full.len() * 10,
        "mended {} bytes for {} bytes of input across {flushes} flushes",
        parser.mender.mended_bytes,
        full.len()
    );
    assert!(
        parser.display_parsed_bytes < full.len() * 25,
        "display-parsed {} bytes for {} bytes of input across {flushes} flushes",
        parser.display_parsed_bytes,
        full.len()
    );
    assert!(
        parser.parsed_bytes < full.len() * 15,
        "canonical-parsed {} bytes for {} bytes of input across {flushes} flushes",
        parser.parsed_bytes,
        full.len()
    );

    // Non-append replacement and finish_display must cleanly reset mender state.
    parser.set_text("Replacement with `inline` and **open");
    assert_eq!(
        content(&parser.display_tree()),
        content(&parse_full(&mend_stream(
            "Replacement with `inline` and **open"
        )))
    );
    parser.finish_display();
    assert!(parser.full_display.is_none());
    assert_eq!(parser.mender.finalized_source, 0);
    assert_eq!(parser.mender.scanned_source, 0);
    assert_eq!(parser.mender.finalized_out_len, 0);
    assert!(parser.mender.finalized_fence.is_none());
    assert!(parser.mender.repaired.is_empty());
}
