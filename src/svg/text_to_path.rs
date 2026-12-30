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
/// 属性へ反映しなければならない。この関数は `<text>` の開始タグだけを
/// 対象にし、既存の font-family 属性（または style 内の font-family
/// 宣言）があればその値を、無ければ属性を追加する。`<tspan>` は親の
/// `<text>` から font-family を継承するので対象外。
pub fn apply_font_family(svg: &str, family: &str) -> String {
    let bytes = svg.as_bytes();
    let needle = b"<text";
    let mut out = String::with_capacity(svg.len());
    let mut cursor = 0;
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
                out.push_str(&rewrite_text_tag(&svg[i..tag_end], family));
                cursor = tag_end;
                i = tag_end;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&svg[cursor..]);
    out
}

fn rewrite_text_tag(tag: &str, family: &str) -> String {
    // Attribute form: font-family="..." or font-family='...'
    if let Some(pos) = find_attr_value_span(tag, "font-family") {
        let (start, end) = pos;
        return format!("{}{}{}", &tag[..start], family, &tag[end..]);
    }
    // Style declaration form: font-family:value inside a style attribute.
    if let Some(idx) = tag.find("font-family") {
        let after = &tag[idx + "font-family".len()..];
        if let Some(colon) = after.find(':') {
            let value_start = idx + "font-family".len() + colon + 1;
            let rest = &tag[value_start..];
            let value_len = rest.find([';', '"', '\'']).unwrap_or(rest.len());
            let value_end = value_start + value_len;
            return format!("{}{}{}", &tag[..value_start], family, &tag[value_end..]);
        }
    }
    // No font-family anywhere: insert one right after `<text`.
    format!("<text font-family=\"{family}\"{}", &tag["<text".len()..])
}

/// Locates the value span (excluding quotes) of `name="..."` / `name='...'`
/// inside a single start tag. Returns byte offsets into `tag`.
fn find_attr_value_span(tag: &str, name: &str) -> Option<(usize, usize)> {
    let mut search_from = 0;
    while let Some(rel) = tag[search_from..].find(name) {
        let idx = search_from + rel;
        let after = tag[idx + name.len()..].trim_start();
        if let Some(after_eq) = after.strip_prefix('=') {
            let after_eq = after_eq.trim_start();
            if let Some(quote) = after_eq.chars().next().filter(|c| *c == '"' || *c == '\'') {
                let value_start = tag.len() - after_eq.len() + 1;
                if let Some(end_rel) = after_eq[1..].find(quote) {
                    return Some((value_start, value_start + end_rel));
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
