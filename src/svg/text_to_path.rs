//! SVG text → glyph path 展開ヘルパ。
//!
//! blueprinter は最終的に PNG/WebP のラスター画像を出す。accessibility や
//! copy/paste は最初から成立していないので、`<text>` 要素を glyph outline まで
//! 展開してしまえば、既存の path jitter (`jitter.rs`) をそのまま当てて文字を
//! 手書き感のある揺れた path として描けるようになる。
//!
//! 使い方: `transform_svg` の前段で本ヘルパを呼び、戻り値の SVG 文字列を後段の
//! roxmltree-based パイプラインに流す。後段は text/tspan がもう来ない前提で動く。
//!
//! フォントが必要な場合（日本語など system fontdb で見つからないとき）は、
//! `--font-dir` 経由でフォントを供給する。フォントが見つからない場合の挙動は
//! usvg 側に委ねており、警告で空 path に展開されるかエラーが返るかは usvg の
//! 仕様に従う。

use std::path::Path;

use resvg::usvg;

/// `<text>` を glyph path に展開した SVG 文字列を返す。
///
/// `font_dir` には追加のフォントディレクトリを指定できる。`None` の場合は
/// system fontdb のみを利用する。
///
/// 入力 SVG に `<text` 要素が含まれない場合は **入力をそのまま返す**。
/// usvg は SVG をパースする際に rect/circle/ellipse/polygon を path に
/// 正規化したり、色名を hex に展開したりするので、text が無いのに usvg を
/// 通してしまうと後段の shape-tag ベースの theme 判定（is_closed_shape 等）が
/// 崩れてしまう。text が無いケースを早期 return することで、既存の SVG
/// パイプラインへの影響を text を含むドキュメントだけに局所化する。
pub fn flatten_text_to_paths(svg: &str, font_dir: Option<&Path>) -> Result<String, String> {
    // 安価な substring 判定で text が無いことが分かれば usvg をスキップする。
    // 厳密な XML パースは後段の roxmltree-based transform_svg に委ねる。
    if !contains_text_element(svg) {
        return Ok(svg.to_string());
    }

    let mut options = usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    if let Some(dir) = font_dir {
        options.fontdb_mut().load_fonts_dir(dir);
    }

    let tree = usvg::Tree::from_str(svg, &options)
        .map_err(|e| format!("Failed to parse SVG for text-to-path flattening: {e}"))?;

    // WriteOptions::default() は preserve_text = false なので、`<text>` は
    // glyph path に展開された状態でシリアライズされる。
    // usvg::Tree::to_string は usvg 0.42 では infallible (String を直接返す)。
    // この関数の Err 経路は上の Tree::from_str のみ。
    Ok(tree.to_string(&usvg::WriteOptions::default()))
}

/// `<text>` 要素の font-family を `family` に書き換えた SVG 文字列を返す。
///
/// glyph path 展開（usvg）は `<text>` の font-family 属性を見てフォントを
/// 解決するため、テーマ固有フォントや `--font-family` 上書きは展開前に
/// 属性へ反映しなければならない。この関数は `<text>` の開始タグを対象に
/// し、既存の font-family 属性と、style 内の font-family 宣言の両方が
/// あれば両方を書き換える（usvg のカスケードでは style 宣言が属性に勝つ
/// ため、片方だけ書き換えると上書きが効かない）。どちらも無ければ属性を
/// 追加する。`<tspan>` は通常は親の `<text>` から継承するが、tspan 自身に
/// font-family 属性／style 宣言がある場合は継承が切れてそちらが勝つので、
/// 自前の指定がある tspan に限って同じ書き換えを行う（指定の無い tspan
/// には追加しない）。
///
/// 素朴さの注意（`contains_text_element` と同様）: これは文字列走査で
/// あり XML パーサではないため、XML コメントや CDATA 内に現れる
/// `<text` / `<tspan` 開始タグらしき文字列も書き換え対象になりうる。
/// コメント内容が変わるだけで描画には影響しないため許容している。
pub fn apply_font_family(svg: &str, family: &str) -> String {
    // (needle, insert a font-family attribute when the tag has none)
    const TARGETS: &[(&[u8], bool)] = &[(b"<text", true), (b"<tspan", false)];
    let bytes = svg.as_bytes();
    let mut out = String::with_capacity(svg.len());
    let mut cursor = 0;
    let mut i = 0;
    while i < bytes.len() {
        let mut matched = false;
        for &(needle, insert_if_missing) in TARGETS {
            if i + needle.len() >= bytes.len() || &bytes[i..i + needle.len()] != needle {
                continue;
            }
            let next = bytes[i + needle.len()];
            if !(next == b' '
                || next == b'>'
                || next == b'\t'
                || next == b'\n'
                || next == b'\r'
                || next == b'/')
            {
                continue;
            }
            // Find the end of this start tag, respecting quoted values.
            let mut j = i + needle.len();
            let mut quote: Option<u8> = None;
            while j < bytes.len() {
                match quote {
                    Some(q) if bytes[j] == q => quote = None,
                    Some(_) => {}
                    None if bytes[j] == b'"' || bytes[j] == b'\'' => quote = Some(bytes[j]),
                    None if bytes[j] == b'>' => break,
                    None => {}
                }
                j += 1;
            }
            let tag_end = (j + 1).min(bytes.len());
            out.push_str(&svg[cursor..i]);
            out.push_str(&rewrite_text_tag(
                &svg[i..tag_end],
                family,
                insert_if_missing,
            ));
            cursor = tag_end;
            i = tag_end;
            matched = true;
            break;
        }
        if !matched {
            i += 1;
        }
    }
    out.push_str(&svg[cursor..]);
    out
}

/// Adapts `family` for splicing inside an attribute delimited by `quote`.
/// The chalk stack quotes family names with single quotes
/// (`'Caveat', …`), so splicing it verbatim into a single-quoted
/// attribute (`font-family='…'`, `style='…'`) would terminate the
/// attribute early and produce malformed XML. When the outer quote is
/// a single quote, inner family names use double quotes instead; when
/// it is a double quote, inner double quotes become single quotes.
///
/// Limitation / mixed quotes: if `family` mixes both quote kinds
/// (only reachable via a pathological user-supplied `--font-family`),
/// blindly swapping one kind would mangle the names delimited by the
/// other kind. For that case the outer-quote character is instead
/// escaped as an XML entity (`&apos;` / `&quot;`): the XML parser
/// decodes it back to the original quote after attribute delimiting,
/// so the CSS the parser sees is unchanged and the XML stays
/// well-formed.
fn adapt_family_for_quote(family: &str, quote: char) -> String {
    if family.contains('\'') && family.contains('"') {
        return match quote {
            '\'' => family.replace('\'', "&apos;"),
            _ => family.replace('"', "&quot;"),
        };
    }
    if quote == '\'' {
        family.replace('\'', "\"")
    } else {
        family.replace('"', "'")
    }
}

fn rewrite_text_tag(tag: &str, family: &str, insert_if_missing: bool) -> String {
    // Collect (value_start, value_end, replacement) edits, then apply
    // them back-to-front so earlier offsets stay valid. Both the
    // font-family attribute and a font-family declaration inside the
    // style attribute are rewritten when both are present: in usvg's
    // cascade the style declaration wins over the attribute, so
    // rewriting only the attribute would silently lose the override.
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    if let Some(attr) = find_attr_value_span(tag, "font-family") {
        edits.push((
            attr.start,
            attr.end,
            adapt_family_for_quote(family, attr.quote),
        ));
    }
    if let Some(style_attr) = find_attr_value_span(tag, "style") {
        let style_value = &tag[style_attr.start..style_attr.end];
        if let Some((rel_start, rel_end)) = find_style_font_family_value_span(style_value) {
            edits.push((
                style_attr.start + rel_start,
                style_attr.start + rel_end,
                adapt_family_for_quote(family, style_attr.quote),
            ));
        }
    }
    if edits.is_empty() {
        if !insert_if_missing {
            return tag.to_string();
        }
        // No font-family anywhere: insert one right after the tag name,
        // double-quoted (with the family adapted for double quotes).
        let name_end = tag
            .char_indices()
            .skip(1)
            .take_while(|(_, c)| c.is_ascii_alphanumeric())
            .map(|(idx, c)| idx + c.len_utf8())
            .last()
            .unwrap_or(1);
        let adapted = adapt_family_for_quote(family, '"');
        return format!(
            "{} font-family=\"{}\"{}",
            &tag[..name_end],
            adapted,
            &tag[name_end..]
        );
    }
    edits.sort_by_key(|(start, _, _)| *start);
    let mut result = tag.to_string();
    for (start, end, replacement) in edits.into_iter().rev() {
        result.replace_range(start..end, &replacement);
    }
    result
}

/// Locates the value span of the `font-family` declaration inside a
/// style attribute value (`font-family: serif; fill: red` → the span of
/// ` serif`). Returns byte offsets relative to `style_value`.
fn find_style_font_family_value_span(style_value: &str) -> Option<(usize, usize)> {
    let mut search_from = 0;
    while let Some(rel) = style_value[search_from..].find("font-family") {
        let idx = search_from + rel;
        let after = &style_value[idx + "font-family".len()..];
        if let Some(colon_rel) = after.find(':') {
            // Only whitespace may sit between the property name and ':'.
            if after[..colon_rel].trim().is_empty() {
                let value_start = idx + "font-family".len() + colon_rel + 1;
                let rest = &style_value[value_start..];
                let value_len = rest.find(';').unwrap_or(rest.len());
                return Some((value_start, value_start + value_len));
            }
        }
        search_from = idx + "font-family".len();
    }
    None
}

struct AttrValueSpan {
    start: usize,
    end: usize,
    quote: char,
}

/// Locates the value span (excluding quotes) of `name="..."` / `name='...'`
/// inside a single start tag, together with the delimiting quote char.
/// Returns byte offsets into `tag`.
fn find_attr_value_span(tag: &str, name: &str) -> Option<AttrValueSpan> {
    let bytes = tag.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = tag[search_from..].find(name) {
        let idx = search_from + rel;
        // The match must start at an attribute-name boundary: the
        // preceding byte must be whitespace (or the start of the tag
        // string). Without this, `style` matches inside `font-style`
        // or `data-style`, and `font-family` inside `data-font-family`,
        // rewriting the wrong attribute and leaving the real one —
        // which wins the cascade — untouched. A preceding `-`,
        // alphanumeric, `_`, `.` or `:` (all valid in longer attribute
        // names) therefore disqualifies the match.
        let at_boundary = idx == 0 || bytes[idx - 1].is_ascii_whitespace();
        if !at_boundary {
            search_from = idx + name.len();
            continue;
        }
        let after = tag[idx + name.len()..].trim_start();
        if let Some(after_eq) = after.strip_prefix('=') {
            let after_eq = after_eq.trim_start();
            if let Some(quote) = after_eq.chars().next().filter(|c| *c == '"' || *c == '\'') {
                let value_start = tag.len() - after_eq.len() + 1;
                if let Some(end_rel) = after_eq[1..].find(quote) {
                    return Some(AttrValueSpan {
                        start: value_start,
                        end: value_start + end_rel,
                        quote,
                    });
                }
            }
        }
        search_from = idx + name.len();
    }
    None
}

/// `<text` で始まる開始タグが含まれるかを判定する。
///
/// XML コメント・CDATA 内の `<text` も誤検出しうるが、その場合は usvg を
/// 通すだけで挙動が壊れることはない（usvg 側で何もしないか正規化されるだけ）。
fn contains_text_element(svg: &str) -> bool {
    // ` <text ` または `<text>` または `<text\n` のように、tag を続ける文字
    // （空白・改行・>・/）が直後に来る場合のみ「text 要素」と判定する。
    // 単に文字列 "text" が含まれているだけのケース（attribute 名等）を除外。
    let bytes = svg.as_bytes();
    let needle = b"<text";
    let mut i = 0;
    while i + needle.len() < bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let next = bytes[i + needle.len()];
            if next == b' '
                || next == b'>'
                || next == b'\t'
                || next == b'\n'
                || next == b'\r'
                || next == b'/'
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_font_family_inserts_attribute_when_missing() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="10" y="20">Hi</text></svg>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert!(out.contains(r#"<text font-family="'Caveat', cursive" x="10""#));
    }

    #[test]
    fn apply_font_family_replaces_existing_attribute() {
        let svg = r#"<text font-family="serif" x="10">Hi</text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert!(out.contains(r#"font-family="'Caveat', cursive""#));
        assert!(!out.contains("serif"));
    }

    #[test]
    fn apply_font_family_replaces_style_declaration() {
        let svg = r#"<text style="font-family: serif; fill: red">Hi</text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert!(out.contains("font-family:'Caveat', cursive; fill: red"));
    }

    #[test]
    fn apply_font_family_replaces_single_quoted_attribute() {
        // MUST: the chalk stack contains single quotes ('Caveat', …), so
        // splicing it verbatim into a single-quoted attribute would close
        // the attribute early and produce malformed XML. Inner family
        // names must switch to double quotes.
        let svg = r#"<text font-family='serif' x="10">Hi</text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert_eq!(
            out,
            r#"<text font-family='"Caveat", cursive' x="10">Hi</text>"#
        );
        assert!(!out.contains("serif"));
        // The rewritten document must still parse and flatten.
        let svg_doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">{out}</svg>"#
        );
        assert!(
            flatten_text_to_paths(&svg_doc, None).is_ok(),
            "single-quoted attribute rewrite produced unparseable SVG: {svg_doc}"
        );
    }

    #[test]
    fn apply_font_family_replaces_single_quoted_style_declaration() {
        // Same quote hazard as the attribute form, via style='…'.
        let svg = r#"<text style='font-family: serif; fill: red'>Hi</text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert_eq!(
            out,
            r#"<text style='font-family:"Caveat", cursive; fill: red'>Hi</text>"#
        );
        let svg_doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">{out}</svg>"#
        );
        assert!(
            flatten_text_to_paths(&svg_doc, None).is_ok(),
            "single-quoted style rewrite produced unparseable SVG: {svg_doc}"
        );
    }

    #[test]
    fn apply_font_family_rewrites_both_attribute_and_style_when_both_present() {
        // usvg's cascade lets the style declaration win over the
        // attribute, so rewriting only the attribute would silently
        // lose the theme/override. Both must be rewritten.
        let svg = r#"<text font-family="serif" style="font-family: serif; fill: red">Hi</text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert!(out.contains(r#"font-family="'Caveat', cursive""#));
        assert!(out.contains("font-family:'Caveat', cursive; fill: red"));
        assert!(!out.contains("serif"));
    }

    #[test]
    fn apply_font_family_rewrites_tspan_with_its_own_font_family() {
        // A tspan carrying its own font-family overrides the inherited
        // one, so it must be rewritten too; a tspan without its own
        // specification inherits from <text> and is left alone.
        let svg = r#"<text font-family="serif"><tspan font-family="serif">A</tspan><tspan>B</tspan></text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert_eq!(
            out,
            r#"<text font-family="'Caveat', cursive"><tspan font-family="'Caveat', cursive">A</tspan><tspan>B</tspan></text>"#
        );
    }

    #[test]
    fn apply_font_family_rewrites_style_not_font_style_prefix() {
        // Regression: `style` must not match inside `font-style`.
        // Previously the font-style value was treated as the style
        // attribute, so the real style declaration (which wins the
        // cascade) was left untouched and the override was lost.
        let svg = r#"<text font-style="italic" style="font-family: serif; fill: red">Hi</text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert_eq!(
            out,
            r#"<text font-style="italic" style="font-family:'Caveat', cursive; fill: red">Hi</text>"#
        );
    }

    #[test]
    fn apply_font_family_rewrites_real_style_not_data_style() {
        // Regression: `style` must not match inside `data-style`, and
        // the `font-family` text inside the data-style value must not
        // be treated as a font-family attribute either.
        let svg = r#"<text data-style="font-family: serif" style="font-family: serif">Hi</text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert_eq!(
            out,
            r#"<text data-style="font-family: serif" style="font-family:'Caveat', cursive">Hi</text>"#
        );
    }

    #[test]
    fn apply_font_family_rewrites_real_font_family_not_data_font_family() {
        // Regression: `font-family` must not match inside
        // `data-font-family`; only the real attribute is rewritten.
        let svg = r#"<text data-font-family="serif" font-family="serif">Hi</text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert_eq!(
            out,
            r#"<text data-font-family="serif" font-family="'Caveat', cursive">Hi</text>"#
        );
    }

    #[test]
    fn apply_font_family_rewrites_tspan_with_its_own_style_declaration() {
        // A tspan carrying its own style font-family overrides the
        // inherited one, so it must be rewritten too; a tspan without
        // its own specification inherits from <text> and is left alone.
        let svg = r#"<text font-family="serif"><tspan style="font-family: serif; fill: red">A</tspan><tspan>B</tspan></text>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert_eq!(
            out,
            r#"<text font-family="'Caveat', cursive"><tspan style="font-family:'Caveat', cursive; fill: red">A</tspan><tspan>B</tspan></text>"#
        );
    }

    #[test]
    fn adapt_family_for_quote_escapes_outer_quote_when_family_mixes_quotes() {
        // Mixed quote kinds: swapping would mangle the other kind's
        // delimiters, so the outer quote is entity-escaped instead.
        assert_eq!(
            adapt_family_for_quote(r#"'A"B', "C'D""#, '\''),
            r#"&apos;A"B&apos;, "C&apos;D""#
        );
        assert_eq!(
            adapt_family_for_quote(r#"'A"B', "C'D""#, '"'),
            r#"'A&quot;B', &quot;C'D&quot;"#
        );
    }

    #[test]
    fn apply_font_family_leaves_other_elements_untouched() {
        let svg =
            r#"<svg><rect font-family="serif" width="10"/><textPath font-family="serif"/></svg>"#;
        let out = apply_font_family(svg, "'Caveat', cursive");
        assert_eq!(out, svg);
    }

    #[test]
    fn flatten_text_to_paths_removes_text_element() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80">
            <rect width="200" height="80" fill="#ffffff"/>
            <text x="20" y="50" font-size="24" fill="#000000">Hi</text>
        </svg>"##;

        let out = flatten_text_to_paths(svg, None).expect("flatten");
        // text element must not survive in the output (either expanded to paths
        // or, when no font matches, dropped silently by usvg).
        assert!(
            !out.contains("<text "),
            "text element should be removed: {out}"
        );
    }

    #[test]
    fn flatten_text_to_paths_returns_err_on_invalid_svg_with_text() {
        // text を含むため early-return がスキップされ、usvg のパース失敗が
        // 表面化する。text を含まない不正 SVG は (text 用処理が走らないので)
        // そのまま pass-through される — それは後段 transform_svg の roxmltree が
        // 拾うので本ヘルパの責務外。
        let result = flatten_text_to_paths("<text>broken without root", None);
        assert!(result.is_err(), "got: {result:?}");
    }

    #[test]
    fn flatten_text_to_paths_passes_text_free_svg_through_unchanged() {
        // text を含まない SVG は usvg を通さず原文をそのまま返す。usvg は
        // rect/circle 等を path に正規化したり色名を hex に展開したりするので、
        // text が無いのに正規化が走ると後段の theme 判定が壊れる。
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><circle cx="50" cy="50" r="20" fill="blue"/></svg>"#;
        let out = flatten_text_to_paths(svg, None).expect("flatten");
        assert_eq!(out, svg);
    }

    #[test]
    fn contains_text_element_matches_real_text_tags() {
        assert!(contains_text_element("<text>foo</text>"));
        assert!(contains_text_element("<text x=\"0\">foo</text>"));
        assert!(contains_text_element("<text\nx=\"0\">foo</text>"));
        assert!(contains_text_element("<text/>"));
    }

    #[test]
    fn contains_text_element_ignores_attribute_substrings() {
        // "text" がアトリビュート名や値に含まれていても、開始タグでなければ false
        assert!(!contains_text_element(r#"<rect id="textbox"/>"#));
        assert!(!contains_text_element(r#"<g class="text-layer"/>"#));
        assert!(!contains_text_element("<svg></svg>"));
    }

    /// 観点: 境界値・空文字。
    /// 空の text 要素や空白だけの text 要素を含む SVG でも panic せず Ok を返す。
    #[test]
    fn flatten_text_to_paths_does_not_panic_on_empty_or_whitespace_text() {
        let svgs = [
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="10" y="20"></text></svg>"##,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="10" y="20">   </text></svg>"##,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text/></svg>"##,
        ];
        for svg in svgs {
            let result = flatten_text_to_paths(svg, None);
            assert!(
                result.is_ok(),
                "empty/whitespace text panicked or errored for {svg}: {result:?}"
            );
        }
    }

    /// 観点: API 失敗 / ファイル系。
    /// 存在しない font_dir を渡しても panic せず、Ok か Err のどちらかに収まる。
    #[test]
    fn flatten_text_to_paths_does_not_panic_with_nonexistent_font_dir() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="10" y="20" font-size="14">Hi</text></svg>"##;
        let result =
            flatten_text_to_paths(svg, Some(Path::new("/nonexistent-path-xyz-blueprinter")));
        // どちらでもよいが panic しないこと。
        let _ = result;
    }

    /// 観点: 境界値・事故パターン。
    /// `<text` 5 バイトちょうど、`<tex` などの切り詰め入力で out-of-bounds せず false を返す。
    #[test]
    fn contains_text_element_handles_truncated_input_at_text_tag_boundary() {
        // 末尾で続き文字 (空白・>・/ 等) が無いので false。
        assert!(!contains_text_element("<text"));
        // tag 名にも届かない切り詰め。
        assert!(!contains_text_element("<tex"));
        assert!(!contains_text_element("<t"));
        assert!(!contains_text_element("<"));
        assert!(!contains_text_element(""));
    }

    #[test]
    fn flatten_text_to_paths_preserves_non_text_elements_alongside_text() {
        // text と一緒に居る shape は usvg で正規化される（rect/circle が path に
        // 展開されるなど）。これは usvg の仕様で、glyph path 化と引き換えに
        // 受け入れる canonicalization。最低限、何らかの path data が
        // 出力に含まれていること（glyph or shape）だけを確認する。
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80">
            <rect x="10" y="10" width="30" height="20" fill="blue"/>
            <text x="50" y="50" font-size="14">Hi</text>
        </svg>"##;

        let out = flatten_text_to_paths(svg, None).expect("flatten");
        assert!(
            out.contains("<path"),
            "should contain at least one path: {out}"
        );
        assert!(!out.contains("<text "), "text should be flattened: {out}");
    }
}
