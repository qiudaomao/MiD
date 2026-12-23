use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use regex::Regex;
use serde_yaml::Value;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub struct YamlField {
    pub key: String,
    pub value: YamlDisplayValue,
}

#[derive(Clone, Debug, PartialEq)]
pub enum YamlDisplayValue {
    Scalar(String),
    List(Vec<String>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedFrontmatter {
    pub raw: String,
    pub fields: Vec<YamlField>,
    pub tags: Vec<String>,
    pub title: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MdInline {
    Text(String),
    Strong(String),
    Emphasis(String),
    Strikethrough(String),
    Code(String),
    Math(String),
    Link { text: String, url: String },
    WikiLink { target: String, alias: String },
    Tag(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum MdBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(Vec<MdInline>),
    ListItem {
        depth: usize,
        ordered: Option<u64>,
        checked: Option<bool>,
        line_hint: usize,
        inlines: Vec<MdInline>,
    },
    CodeBlock {
        language: String,
        code: String,
    },
    MathBlock(String),
    BlockQuote(String),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Image {
        alt: String,
        path: String,
    },
    ThematicBreak,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSyntaxKind {
    Normal,
    Heading(u8),
    CodeFence,
    CodeBody,
    MathBlock,
    FrontmatterFence,
    FrontmatterKey,
    BlockQuote,
    ListItem,
    CheckboxDone,
    CheckboxOpen,
    ImageEmbed,
    Rule,
}

/// Fast single-pass O(N) line classifier for editor syntax highlighting.
pub fn compute_line_syntax(lines: &[String], is_markdown: bool) -> Vec<LineSyntaxKind> {
    let mut out = Vec::with_capacity(lines.len());
    if !is_markdown {
        out.resize(lines.len(), LineSyntaxKind::Normal);
        return out;
    }

    let mut in_frontmatter = lines.first().is_some_and(|l| l.trim() == "---");
    let mut in_code_block = false;
    let mut in_math_block = false;

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if idx == 0 && in_frontmatter {
            out.push(LineSyntaxKind::FrontmatterFence);
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" || trimmed == "..." {
                in_frontmatter = false;
                out.push(LineSyntaxKind::FrontmatterFence);
            } else {
                out.push(LineSyntaxKind::FrontmatterKey);
            }
            continue;
        }

        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_block = !in_code_block;
            out.push(LineSyntaxKind::CodeFence);
            continue;
        }
        if in_code_block {
            out.push(LineSyntaxKind::CodeBody);
            continue;
        }

        if trimmed == "$$" || (trimmed.starts_with("$$") && trimmed.ends_with("$$") && trimmed.len() >= 4) {
            if trimmed == "$$" {
                in_math_block = !in_math_block;
            }
            out.push(LineSyntaxKind::MathBlock);
            continue;
        }
        if in_math_block {
            out.push(LineSyntaxKind::MathBlock);
            continue;
        }

        if trimmed.starts_with('#') {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if hashes > 0 && hashes <= 6 && trimmed.as_bytes().get(hashes) == Some(&b' ') {
                out.push(LineSyntaxKind::Heading(hashes as u8));
                continue;
            }
        }
        if trimmed.starts_with("- [x] ") || trimmed.starts_with("- [X] ") {
            out.push(LineSyntaxKind::CheckboxDone);
        } else if trimmed.starts_with("- [ ] ") {
            out.push(LineSyntaxKind::CheckboxOpen);
        } else if trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed.starts_with("+ ")
        {
            out.push(LineSyntaxKind::ListItem);
        } else if trimmed.starts_with('>') {
            out.push(LineSyntaxKind::BlockQuote);
        } else if trimmed.starts_with("![") || trimmed.starts_with("![[") {
            out.push(LineSyntaxKind::ImageEmbed);
        } else if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            out.push(LineSyntaxKind::Rule);
        } else {
            out.push(LineSyntaxKind::Normal);
        }
    }

    out
}

/// Serialize structured `YamlField` entries back into a clean YAML frontmatter header,
/// preserving the markdown body below untouched. Removes the frontmatter block if `fields` is empty.
pub fn update_frontmatter_fields(doc: &str, fields: &[YamlField]) -> String {
    let (_, body) = split_frontmatter(doc);
    let clean_body = body.trim_start_matches(['\r', '\n']);

    if fields.is_empty() {
        return clean_body.to_string();
    }

    let mut map = serde_yaml::Mapping::new();
    for field in fields {
        let key = field.key.trim();
        if key.is_empty() {
            continue;
        }
        let val = match &field.value {
            YamlDisplayValue::Scalar(s) => Value::String(s.clone()),
            YamlDisplayValue::List(items) => Value::Sequence(
                items
                    .iter()
                    .map(|item| Value::String(item.clone()))
                    .collect(),
            ),
        };
        map.insert(Value::String(key.to_string()), val);
    }

    if map.is_empty() {
        return clean_body.to_string();
    }

    let yaml_body = serde_yaml::to_string(&Value::Mapping(map)).unwrap_or_default();
    let yaml_trimmed = yaml_body
        .strip_prefix("---\n")
        .unwrap_or(&yaml_body)
        .trim_end();

    let mut out = String::with_capacity(yaml_trimmed.len() + clean_body.len() + 16);
    out.push_str("---\n");
    out.push_str(yaml_trimmed);
    out.push_str("\n---\n");
    if !clean_body.is_empty() {
        out.push('\n');
        out.push_str(clean_body);
    }
    out
}

/// Split YAML frontmatter (`---` ... `---`) from the markdown body.
pub fn split_frontmatter(input: &str) -> (Option<ParsedFrontmatter>, &str) {
    let normalized = input.strip_prefix('\u{feff}').unwrap_or(input);
    let Some(after_open) = normalized
        .strip_prefix("---\r\n")
        .or_else(|| normalized.strip_prefix("---\n"))
    else {
        return (None, normalized);
    };

    let mut offset = 0usize;
    let mut found_end = None;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed == "---" || trimmed == "..." {
            found_end = Some((offset, offset + line.len()));
            break;
        }
        offset += line.len();
    }

    // Handle EOF closing delimiter without trailing newline
    if found_end.is_none() {
        let tail = &after_open[offset..];
        if tail.trim() == "---" || tail.trim() == "..." {
            found_end = Some((offset, after_open.len()));
        }
    }

    let Some((raw_end, body_start)) = found_end else {
        return (None, normalized);
    };

    let raw = after_open[..raw_end].to_string();
    let body = &after_open[body_start..];
    let parsed = parse_yaml_frontmatter(&raw);
    (Some(parsed), body)
}

pub fn parse_yaml_frontmatter(raw: &str) -> ParsedFrontmatter {
    let mut result = ParsedFrontmatter {
        raw: raw.to_string(),
        ..Default::default()
    };

    match serde_yaml::from_str::<Value>(raw) {
        Ok(Value::Mapping(map)) => {
            for (k, v) in map {
                let key = yaml_value_to_string(&k);
                let display = match &v {
                    Value::Sequence(seq) => {
                        let items: Vec<String> = seq
                            .iter()
                            .map(yaml_value_to_string)
                            .filter(|s| !s.is_empty())
                            .collect();
                        if key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag") {
                            for item in &items {
                                let clean = item.trim_start_matches('#').trim().to_string();
                                if !clean.is_empty() {
                                    result.tags.push(clean);
                                }
                            }
                        }
                        YamlDisplayValue::List(items)
                    }
                    _ => {
                        let s = yaml_value_to_string(&v);
                        if key.eq_ignore_ascii_case("title") && !s.is_empty() {
                            result.title = Some(s.clone());
                        }
                        if key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag") {
                            for piece in s.split(|c: char| c == ',' || c.is_whitespace()) {
                                let clean = piece.trim_start_matches('#').trim();
                                if !clean.is_empty() {
                                    result.tags.push(clean.to_string());
                                }
                            }
                        }
                        YamlDisplayValue::Scalar(s)
                    }
                };
                result.fields.push(YamlField {
                    key,
                    value: display,
                });
            }
        }
        Ok(Value::Null) => {}
        Ok(other) => {
            result.fields.push(YamlField {
                key: "metadata".to_string(),
                value: YamlDisplayValue::Scalar(yaml_value_to_string(&other)),
            });
        }
        Err(err) => {
            result.error = Some(err.to_string());
        }
    }

    result
}

fn yaml_value_to_string(v: &Value) -> String {
    match v {
        Value::Null => "".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Sequence(seq) => seq
            .iter()
            .map(yaml_value_to_string)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Mapping(map) => map
            .iter()
            .map(|(k, v)| format!("{}: {}", yaml_value_to_string(k), yaml_value_to_string(v)))
            .collect::<Vec<_>>()
            .join(", "),
        Value::Tagged(tagged) => yaml_value_to_string(&tagged.value),
    }
}

/// Extract all tags from both YAML frontmatter and inline `#tag` occurrences in body.
pub fn extract_all_tags(content: &str) -> Vec<String> {
    let mut tags = BTreeSet::new();
    let (fm, body) = split_frontmatter(content);
    if let Some(fm) = fm {
        for t in fm.tags {
            if !t.is_empty() {
                tags.insert(t);
            }
        }
    }

    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    let re = TAG_RE.get_or_init(|| {
        Regex::new(r"(?:^|[\s(])#([A-Za-z][A-Za-z0-9_\-/]*)").unwrap()
    });

    let mut in_fenced_code = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fenced_code = !in_fenced_code;
            continue;
        }
        if in_fenced_code {
            continue;
        }
        for caps in re.captures_iter(line) {
            if let Some(m) = caps.get(1) {
                tags.insert(m.as_str().to_string());
            }
        }
    }

    tags.into_iter().collect()
}

/// Parse markdown body into renderable blocks (including Obsidian `![[image.png]]` embeds
/// and `$$ ... $$` display math blocks).
pub fn parse_markdown_blocks(body: &str) -> Vec<MdBlock> {
    // Expand Obsidian wikilink image embeds `![[path|alt]]` and `$$ ... $$` math fences
    let expanded_embeds = preprocess_obsidian_embeds(body);
    let expanded = preprocess_math_blocks(&expanded_embeds);

    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_TABLES);

    let parser = Parser::new_ext(&expanded, opts);
    let mut blocks = Vec::new();

    let mut heading_level: Option<u8> = None;
    let mut heading_text = String::new();

    let mut in_paragraph = false;
    let mut current_inlines: Vec<MdInline> = Vec::new();
    let mut plain_buf = String::new();

    let flush_plain = |buf: &mut String, in_item: bool, item_inlines: &mut Vec<MdInline>, current_inlines: &mut Vec<MdInline>| {
        if !buf.is_empty() {
            let target = if in_item { item_inlines } else { current_inlines };
            push_text_with_tags_and_wikilinks(target, buf);
            buf.clear();
        }
    };

    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut code_buf = String::new();

    let mut in_blockquote = false;
    let mut quote_buf = String::new();

    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut in_item = false;
    let mut item_checked: Option<bool> = None;
    let mut item_inlines: Vec<MdInline> = Vec::new();
    let mut task_counter = 0usize;

    let mut in_strong = false;
    let mut in_emphasis = false;
    let mut in_strikethrough = false;
    let mut link_url: Option<String> = None;
    let mut link_text = String::new();

    let mut in_image = false;
    let mut image_url = String::new();
    let mut image_alt = String::new();

    let mut in_table = false;
    let mut in_table_head = false;
    let mut table_headers: Vec<String> = Vec::new();
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut in_table_cell = false;
    let mut cell_buf = String::new();

    for event in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                heading_level = Some(match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                });
                heading_text.clear();
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(level) = heading_level.take() {
                    blocks.push(MdBlock::Heading {
                        level,
                        text: std::mem::take(&mut heading_text),
                    });
                }
            }
            Event::Start(Tag::Table(_)) => {
                in_table = true;
                table_headers.clear();
                table_rows.clear();
            }
            Event::End(TagEnd::Table) => {
                in_table = false;
                blocks.push(MdBlock::Table {
                    headers: std::mem::take(&mut table_headers),
                    rows: std::mem::take(&mut table_rows),
                });
            }
            Event::Start(Tag::TableHead) => {
                in_table_head = true;
                current_row.clear();
            }
            Event::End(TagEnd::TableHead) => {
                in_table_head = false;
                table_headers = std::mem::take(&mut current_row);
            }
            Event::Start(Tag::TableRow) => {
                current_row.clear();
            }
            Event::End(TagEnd::TableRow) => {
                if !in_table_head && !current_row.is_empty() {
                    table_rows.push(std::mem::take(&mut current_row));
                }
            }
            Event::Start(Tag::TableCell) => {
                in_table_cell = true;
                cell_buf.clear();
            }
            Event::End(TagEnd::TableCell) => {
                in_table_cell = false;
                current_row.push(cell_buf.trim().to_string());
                cell_buf.clear();
            }
            Event::Start(Tag::Paragraph) => {
                if !in_item && !in_blockquote && !in_table {
                    in_paragraph = true;
                    current_inlines.clear();
                }
            }
            Event::End(TagEnd::Paragraph) => {
                if in_paragraph {
                    flush_plain(&mut plain_buf, false, &mut item_inlines, &mut current_inlines);
                    in_paragraph = false;
                    let inlines = std::mem::take(&mut current_inlines);
                    if !inlines.is_empty() {
                        blocks.push(MdBlock::Paragraph(inlines));
                    }
                } else if in_blockquote && !quote_buf.is_empty() {
                    quote_buf.push('\n');
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                in_code_block = true;
                code_buf.clear();
                code_lang = match kind {
                    CodeBlockKind::Fenced(lang) => lang.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                let lang = std::mem::take(&mut code_lang);
                let code = std::mem::take(&mut code_buf);
                if lang == "__mid_math__" {
                    blocks.push(MdBlock::MathBlock(code.trim().to_string()));
                } else {
                    blocks.push(MdBlock::CodeBlock {
                        language: lang,
                        code,
                    });
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                in_blockquote = true;
                quote_buf.clear();
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                in_blockquote = false;
                let text = quote_buf.trim().to_string();
                quote_buf.clear();
                if !text.is_empty() {
                    blocks.push(MdBlock::BlockQuote(text));
                }
            }
            Event::Start(Tag::List(start)) => {
                list_stack.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                list_stack.pop();
            }
            Event::Start(Tag::Item) => {
                in_item = true;
                item_checked = None;
                item_inlines.clear();
            }
            Event::End(TagEnd::Item) => {
                flush_plain(&mut plain_buf, true, &mut item_inlines, &mut current_inlines);
                in_item = false;
                let depth = list_stack.len().saturating_sub(1);
                let ordered = list_stack.last_mut().and_then(|n| {
                    let cur = *n;
                    if let Some(v) = n {
                        *v += 1;
                    }
                    cur
                });
                let hint = if item_checked.is_some() {
                    let idx = task_counter;
                    task_counter += 1;
                    idx
                } else {
                    0
                };
                blocks.push(MdBlock::ListItem {
                    depth,
                    ordered,
                    checked: item_checked.take(),
                    line_hint: hint,
                    inlines: std::mem::take(&mut item_inlines),
                });
            }
            Event::TaskListMarker(checked) => {
                item_checked = Some(checked);
            }
            Event::Start(Tag::Strong) => {
                flush_plain(&mut plain_buf, in_item, &mut item_inlines, &mut current_inlines);
                in_strong = true;
            }
            Event::End(TagEnd::Strong) => in_strong = false,
            Event::Start(Tag::Emphasis) => {
                flush_plain(&mut plain_buf, in_item, &mut item_inlines, &mut current_inlines);
                in_emphasis = true;
            }
            Event::End(TagEnd::Emphasis) => in_emphasis = false,
            Event::Start(Tag::Strikethrough) => {
                flush_plain(&mut plain_buf, in_item, &mut item_inlines, &mut current_inlines);
                in_strikethrough = true;
            }
            Event::End(TagEnd::Strikethrough) => in_strikethrough = false,
            Event::Start(Tag::Link { dest_url, .. }) => {
                flush_plain(&mut plain_buf, in_item, &mut item_inlines, &mut current_inlines);
                link_url = Some(dest_url.to_string());
                link_text.clear();
            }
            Event::End(TagEnd::Link) => {
                if let Some(url) = link_url.take() {
                    let inline = MdInline::Link {
                        text: if link_text.is_empty() {
                            url.clone()
                        } else {
                            std::mem::take(&mut link_text)
                        },
                        url,
                    };
                    if in_table_cell {
                        if let MdInline::Link { text, .. } = inline {
                            cell_buf.push_str(&text);
                        }
                    } else if in_item {
                        item_inlines.push(inline);
                    } else if in_paragraph {
                        current_inlines.push(inline);
                    }
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                flush_plain(&mut plain_buf, in_item, &mut item_inlines, &mut current_inlines);
                in_image = true;
                image_url = dest_url.to_string();
                image_alt.clear();
            }
            Event::End(TagEnd::Image) => {
                in_image = false;
                let url = std::mem::take(&mut image_url);
                let alt = std::mem::take(&mut image_alt);
                if in_paragraph && !current_inlines.is_empty() {
                    let flushed = std::mem::take(&mut current_inlines);
                    blocks.push(MdBlock::Paragraph(flushed));
                }
                blocks.push(MdBlock::Image { alt, path: url });
            }
            Event::Rule => {
                blocks.push(MdBlock::ThematicBreak);
            }
            Event::Code(code) => {
                let s = code.to_string();
                if in_table_cell {
                    cell_buf.push_str(&s);
                } else if heading_level.is_some() {
                    heading_text.push_str(&s);
                } else if in_blockquote {
                    quote_buf.push('`');
                    quote_buf.push_str(&s);
                    quote_buf.push('`');
                } else {
                    flush_plain(&mut plain_buf, in_item, &mut item_inlines, &mut current_inlines);
                    if in_item {
                        item_inlines.push(MdInline::Code(s));
                    } else {
                        current_inlines.push(MdInline::Code(s));
                    }
                }
            }
            Event::Text(text) => {
                let s = text.as_ref();
                if in_image {
                    image_alt.push_str(s);
                } else if in_code_block {
                    code_buf.push_str(s);
                } else if in_table_cell {
                    cell_buf.push_str(s);
                } else if heading_level.is_some() {
                    heading_text.push_str(s);
                } else if in_blockquote {
                    quote_buf.push_str(s);
                } else if link_url.is_some() {
                    link_text.push_str(s);
                } else if in_strikethrough {
                    let target = if in_item {
                        &mut item_inlines
                    } else {
                        &mut current_inlines
                    };
                    target.push(MdInline::Strikethrough(s.to_string()));
                } else if in_strong {
                    let target = if in_item {
                        &mut item_inlines
                    } else {
                        &mut current_inlines
                    };
                    target.push(MdInline::Strong(s.to_string()));
                } else if in_emphasis {
                    let target = if in_item {
                        &mut item_inlines
                    } else {
                        &mut current_inlines
                    };
                    target.push(MdInline::Emphasis(s.to_string()));
                } else {
                    plain_buf.push_str(s);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if in_table_cell {
                    cell_buf.push(' ');
                } else if in_blockquote {
                    quote_buf.push('\n');
                } else if in_item || in_paragraph {
                    plain_buf.push(' ');
                }
            }
            _ => {}
        }
    }

    blocks
}

fn push_text_with_tags_and_wikilinks(target: &mut Vec<MdInline>, s: &str) {
    // Fast-path: no `#`, no `[[`, and no `$` means plain text with zero regex work!
    if !s.contains('#') && !s.contains("[[") && !s.contains('$') {
        target.push(MdInline::Text(s.to_string()));
        return;
    }

    if s.contains('$') {
        push_text_with_math(target, s);
        return;
    }

    push_text_with_wikilinks(target, s);
}

fn push_text_with_math(target: &mut Vec<MdInline>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut plain_start = 0usize;

    while i < len {
        if bytes[i] == b'$' {
            // Skip escaped \$ or $$
            if i > 0 && bytes[i - 1] == b'\\' {
                i += 1;
                continue;
            }
            if i + 1 < len && bytes[i + 1] == b'$' {
                i += 2;
                continue;
            }
            // Look for closing `$` (non-empty, not starting with space unless closing)
            if let Some(rel_end) = s[i + 1..].find('$') {
                let close = i + 1 + rel_end;
                let inner = &s[i + 1..close];
                if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                    if i > plain_start {
                        push_text_with_wikilinks(target, &s[plain_start..i]);
                    }
                    target.push(MdInline::Math(inner.to_string()));
                    i = close + 1;
                    plain_start = i;
                    continue;
                }
            }
        }
        let ch_len = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }

    if plain_start < len {
        push_text_with_wikilinks(target, &s[plain_start..]);
    }
}

fn push_text_with_wikilinks(target: &mut Vec<MdInline>, s: &str) {
    if !s.contains('#') && !s.contains("[[") {
        target.push(MdInline::Text(s.to_string()));
        return;
    }

    if s.contains("[[") {
        static WIKI_RE: OnceLock<Regex> = OnceLock::new();
        let re = WIKI_RE.get_or_init(|| Regex::new(r"\[\[([^\]|]+)(?:\|([^\]]+))?\]\]").unwrap());
        let mut last = 0usize;
        for caps in re.captures_iter(s) {
            let full = caps.get(0).unwrap();
            if full.start() > last {
                push_text_with_tags(target, &s[last..full.start()]);
            }
            let tgt = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            let alias = caps.get(2).map(|m| m.as_str().trim()).unwrap_or(tgt);
            target.push(MdInline::WikiLink {
                target: tgt.to_string(),
                alias: alias.to_string(),
            });
            last = full.end();
        }
        if last < s.len() {
            push_text_with_tags(target, &s[last..]);
        }
        return;
    }

    push_text_with_tags(target, s);
}

/// Convert `$$ ... $$` display math blocks into synthetic `__mid_math__` fenced code blocks
/// outside normal code fences so pulldown-cmark preserves raw TeX verbatim.
fn preprocess_math_blocks(body: &str) -> Cow<'_, str> {
    if !body.contains("$$") {
        return Cow::Borrowed(body);
    }
    let mut out = String::with_capacity(body.len() + 32);
    let mut in_code = false;
    let mut in_math = false;

    for line in body.split_inclusive('\n') {
        let trimmed = line.trim();
        if !in_math && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
            in_code = !in_code;
            out.push_str(line);
            continue;
        }
        if in_code {
            out.push_str(line);
            continue;
        }
        if !in_math && trimmed.starts_with("$$") && trimmed.ends_with("$$") && trimmed.len() > 4 {
            let inner = trimmed[2..trimmed.len() - 2].trim();
            out.push_str("\n```__mid_math__\n");
            out.push_str(inner);
            out.push_str("\n```\n");
            continue;
        }
        if trimmed == "$$" {
            if !in_math {
                in_math = true;
                out.push_str("\n```__mid_math__\n");
            } else {
                in_math = false;
                out.push_str("```\n");
            }
            continue;
        }
        out.push_str(line);
    }
    if in_math {
        out.push_str("\n```\n");
    }
    Cow::Owned(out)
}

/// Render common LaTeX math symbols & expressions into crisp readable Unicode typography.
pub fn pretty_math_text(tex: &str) -> String {
    let mut s = tex.trim().to_string();

    // Handle simple \frac{a}{b} -> (a)/(b)
    static FRAC_RE: OnceLock<Regex> = OnceLock::new();
    let frac_re = FRAC_RE.get_or_init(|| Regex::new(r"\\frac\{([^{}]+)\}\{([^{}]+)\}").unwrap());
    for _ in 0..4 {
        let next = frac_re.replace_all(&s, "($1)/($2)").to_string();
        if next == s {
            break;
        }
        s = next;
    }

    // Handle \sqrt{x} -> √(x)
    static SQRT_RE: OnceLock<Regex> = OnceLock::new();
    let sqrt_re = SQRT_RE.get_or_init(|| Regex::new(r"\\sqrt\{([^{}]+)\}").unwrap());
    s = sqrt_re.replace_all(&s, "√($1)").to_string();

    const REPLACEMENTS: &[(&str, &str)] = &[
        ("\\alpha", "α"),
        ("\\beta", "β"),
        ("\\gamma", "γ"),
        ("\\delta", "δ"),
        ("\\epsilon", "ε"),
        ("\\varepsilon", "ε"),
        ("\\zeta", "ζ"),
        ("\\eta", "η"),
        ("\\theta", "θ"),
        ("\\lambda", "λ"),
        ("\\mu", "μ"),
        ("\\nu", "ν"),
        ("\\xi", "ξ"),
        ("\\pi", "π"),
        ("\\rho", "ρ"),
        ("\\sigma", "σ"),
        ("\\tau", "τ"),
        ("\\phi", "φ"),
        ("\\varphi", "φ"),
        ("\\chi", "χ"),
        ("\\psi", "ψ"),
        ("\\omega", "ω"),
        ("\\Gamma", "Γ"),
        ("\\Delta", "Δ"),
        ("\\Theta", "Θ"),
        ("\\Lambda", "Λ"),
        ("\\Pi", "Π"),
        ("\\Sigma", "Σ"),
        ("\\Phi", "Φ"),
        ("\\Psi", "Ψ"),
        ("\\Omega", "Ω"),
        ("\\sum", "∑"),
        ("\\prod", "∏"),
        ("\\int", "∫"),
        ("\\oint", "∮"),
        ("\\partial", "∂"),
        ("\\nabla", "∇"),
        ("\\infty", "∞"),
        ("\\pm", "±"),
        ("\\mp", "∓"),
        ("\\times", "×"),
        ("\\cdot", "·"),
        ("\\div", "÷"),
        ("\\neq", "≠"),
        ("\\ne", "≠"),
        ("\\leq", "≤"),
        ("\\le", "≤"),
        ("\\geq", "≥"),
        ("\\ge", "≥"),
        ("\\approx", "≈"),
        ("\\equiv", "≡"),
        ("\\sim", "∼"),
        ("\\propto", "∝"),
        ("\\rightarrow", "→"),
        ("\\leftarrow", "←"),
        ("\\leftrightarrow", "↔"),
        ("\\Rightarrow", "⇒"),
        ("\\Leftarrow", "⇐"),
        ("\\Leftrightarrow", "⇔"),
        ("\\to", "→"),
        ("\\in", "∈"),
        ("\\notin", "∉"),
        ("\\subset", "⊂"),
        ("\\subseteq", "⊆"),
        ("\\cup", "∪"),
        ("\\cap", "∩"),
        ("\\forall", "∀"),
        ("\\exists", "∃"),
        ("\\emptyset", "∅"),
        ("\\ldots", "…"),
        ("\\cdots", "⋯"),
        ("\\left", ""),
        ("\\right", ""),
        ("^0", "⁰"),
        ("^1", "¹"),
        ("^2", "²"),
        ("^3", "³"),
        ("^4", "⁴"),
        ("^5", "⁵"),
        ("^6", "⁶"),
        ("^7", "⁷"),
        ("^8", "⁸"),
        ("^9", "⁹"),
        ("^n", "ⁿ"),
        ("^i", "ⁱ"),
        ("_0", "₀"),
        ("_1", "₁"),
        ("_2", "₂"),
        ("_3", "₃"),
        ("_i", "ᵢ"),
        ("_n", "ₙ"),
    ];

    for (from, to) in REPLACEMENTS {
        if s.contains(from) {
            s = s.replace(from, to);
        }
    }
    s
}

/// Parsed Markdown table span inside raw editor lines (for interactive visual table editing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownTableBlock {
    pub start_row: usize,
    pub end_row: usize, // inclusive
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

fn parse_pipe_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let stripped = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed.strip_prefix('|').unwrap_or(trimmed));
    let cells: Vec<String> = stripped.split('|').map(|c| c.trim().to_string()).collect();
    if cells.is_empty() {
        None
    } else {
        Some(cells)
    }
}

fn is_table_separator_line(line: &str) -> bool {
    let Some(cells) = parse_pipe_row(line) else {
        return false;
    };
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim();
            !t.is_empty()
                && t.contains('-')
                && t.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
        })
}

/// Locate all Markdown GFM tables in `lines` along with their exact line ranges.
pub fn find_table_blocks(lines: &[String]) -> Vec<MarkdownTableBlock> {
    let mut tables = Vec::new();
    let mut i = 0usize;
    let mut in_code = false;

    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if in_code {
            i += 1;
            continue;
        }

        if i + 1 < lines.len() && is_table_separator_line(&lines[i + 1]) {
            if let Some(headers) = parse_pipe_row(&lines[i]) {
                let col_count = headers.len().max(1);
                let start_row = i;
                let mut end_row = i + 1;
                let mut rows = Vec::new();
                let mut j = i + 2;
                while j < lines.len() {
                    if lines[j].trim().is_empty() || !lines[j].contains('|') {
                        break;
                    }
                    if let Some(mut cells) = parse_pipe_row(&lines[j]) {
                        cells.resize(col_count, String::new());
                        rows.push(cells);
                        end_row = j;
                        j += 1;
                    } else {
                        break;
                    }
                }
                tables.push(MarkdownTableBlock {
                    start_row,
                    end_row,
                    headers,
                    rows,
                });
                i = end_row + 1;
                continue;
            }
        }
        i += 1;
    }

    tables
}

/// Serialize table headers and data rows back into clean aligned Markdown pipe lines.
pub fn serialize_markdown_table(headers: &[String], rows: &[Vec<String>]) -> Vec<String> {
    let cols = headers
        .len()
        .max(rows.iter().map(|r| r.len()).max().unwrap_or(0))
        .max(1);
    let format_row = |cells: &[String]| -> String {
        let mut out = String::from("|");
        for c in 0..cols {
            let val = cells
                .get(c)
                .map(|s| s.replace('|', "\\|").replace('\n', " "))
                .unwrap_or_default();
            out.push(' ');
            out.push_str(val.trim());
            out.push_str(" |");
        }
        out
    };

    let mut lines = Vec::with_capacity(rows.len() + 2);
    lines.push(format_row(headers));
    let mut sep = String::from("|");
    for _ in 0..cols {
        sep.push_str(" --- |");
    }
    lines.push(sep);
    for row in rows {
        lines.push(format_row(row));
    }
    lines
}

fn push_text_with_tags(target: &mut Vec<MdInline>, s: &str) {
    if !s.contains('#') {
        target.push(MdInline::Text(s.to_string()));
        return;
    }
    static INLINE_TAG_RE: OnceLock<Regex> = OnceLock::new();
    let re = INLINE_TAG_RE.get_or_init(|| {
        Regex::new(r"(^|[\s(])(#[A-Za-z][A-Za-z0-9_\-/]*)").unwrap()
    });

    let mut last = 0usize;
    for caps in re.captures_iter(s) {
        let full = caps.get(0).unwrap();
        let prefix = caps.get(1).unwrap();
        let tag = caps.get(2).unwrap();
        let before_end = full.start() + prefix.as_str().len();
        if before_end > last {
            target.push(MdInline::Text(s[last..before_end].to_string()));
        }
        target.push(MdInline::Tag(tag.as_str().to_string()));
        last = tag.end();
    }
    if last < s.len() {
        target.push(MdInline::Text(s[last..].to_string()));
    }
}

fn preprocess_obsidian_embeds(body: &str) -> Cow<'_, str> {
    if !body.contains("![[") {
        return Cow::Borrowed(body);
    }
    static EMBED_RE: OnceLock<Regex> = OnceLock::new();
    let re = EMBED_RE.get_or_init(|| Regex::new(r"!\[\[([^\]|]+)(?:\|([^\]]*))?\]\]").unwrap());
    re.replace_all(body, |caps: &regex::Captures| {
        let path = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
        let alt = caps.get(2).map(|m| m.as_str().trim()).unwrap_or(path);
        format!("![{}]({})", alt, path)
    })
}

/// Toggle the N-th markdown checkbox (`- [ ]` / `- [x]`) in raw document text.
pub fn toggle_checkbox_at(content: &str, checkbox_index: usize) -> Option<String> {
    let mut count = 0usize;
    let mut out = String::with_capacity(content.len());
    let mut toggled = false;
    let mut in_frontmatter = false;

    for (line_idx, line) in content.split_inclusive('\n').enumerate() {
        let trimmed = line.trim_start();
        if line_idx == 0 && (trimmed.starts_with("---\n") || trimmed.starts_with("---\r\n")) {
            in_frontmatter = true;
            out.push_str(line);
            continue;
        }
        if in_frontmatter {
            if trimmed == "---\n" || trimmed == "---\r\n" || trimmed == "---" {
                in_frontmatter = false;
            }
            out.push_str(line);
            continue;
        }

        if !toggled {
            if let Some(pos) = line.find("- [ ] ") {
                if count == checkbox_index {
                    out.push_str(&line[..pos]);
                    out.push_str("- [x] ");
                    out.push_str(&line[pos + 6..]);
                    toggled = true;
                    continue;
                }
                count += 1;
            } else if let Some(pos) = line.find("- [x] ")
                .or_else(|| line.find("- [X] "))
            {
                if count == checkbox_index {
                    out.push_str(&line[..pos]);
                    out.push_str("- [ ] ");
                    out.push_str(&line[pos + 6..]);
                    toggled = true;
                    continue;
                }
                count += 1;
            }
        }
        out.push_str(line);
    }

    if toggled { Some(out) } else { None }
}

/// Inline Markdown span kinds for live-styled merged editor highlighting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineTokenKind {
    SyntaxDim,
    Bold,
    Italic,
    Strike,
    Code,
    Math,
    Link,
    Tag,
}

/// Extract a local image path from a Markdown image line (`![alt](path)` or `![[path]]`) for live inline preview.
pub fn extract_line_image_ref(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if let Some(start) = trimmed.find("![[") {
        let rest = &trimmed[start + 3..];
        if let Some(end) = rest.find("]]") {
            let inner = &rest[..end];
            let path = inner.split('|').next().unwrap_or(inner).trim();
            if !path.is_empty() {
                return Some(path.to_string());
            }
        }
    }
    if let Some(start) = trimmed.find("![") {
        let rest = &trimmed[start + 2..];
        if let Some(mid) = rest.find("](") {
            let after = &rest[mid + 2..];
            if let Some(end) = after.find(')') {
                let path = after[..end].trim();
                if !path.is_empty() {
                    return Some(path.to_string());
                }
            }
        }
    }
    None
}

/// Parse strictly sorted, non-overlapping UTF-8 byte ranges for inline Markdown syntax highlighting
/// inside the merged live-styled editor (safe for ASCII, Chinese/CJK, and emoji).
pub fn parse_inline_syntax_spans(line: &str) -> Vec<(std::ops::Range<usize>, InlineTokenKind)> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    // Leading heading hashes `# `, `## `, ...
    let leading_ws = bytes.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
    if leading_ws < len && bytes[leading_ws] == b'#' {
        let hash_end = leading_ws
            + bytes[leading_ws..]
                .iter()
                .take_while(|&&b| b == b'#')
                .count();
        if hash_end - leading_ws <= 6 && hash_end < len && bytes[hash_end] == b' ' {
            spans.push((leading_ws..hash_end + 1, InlineTokenKind::SyntaxDim));
            i = hash_end + 1;
        }
    } else if leading_ws < len && bytes[leading_ws] == b'>' {
        let end = if leading_ws + 1 < len && bytes[leading_ws + 1] == b' ' {
            leading_ws + 2
        } else {
            leading_ws + 1
        };
        spans.push((leading_ws..end, InlineTokenKind::SyntaxDim));
        i = end;
    } else if line[leading_ws..].starts_with("- [ ] ")
        || line[leading_ws..].starts_with("- [x] ")
        || line[leading_ws..].starts_with("- [X] ")
        || line[leading_ws..].starts_with("* [ ] ")
        || line[leading_ws..].starts_with("* [x] ")
        || line[leading_ws..].starts_with("* [X] ")
    {
        spans.push((leading_ws..leading_ws + 6, InlineTokenKind::Link));
        i = leading_ws + 6;
    } else if line[leading_ws..].starts_with("- ") || line[leading_ws..].starts_with("* ") {
        spans.push((leading_ws..leading_ws + 2, InlineTokenKind::SyntaxDim));
        i = leading_ws + 2;
    }

    while i < len {
        // 1. Inline code: `code`
        if bytes[i] == b'`' {
            if let Some(rel_end) = line[i + 1..].find('`') {
                let close = i + 1 + rel_end;
                spans.push((i..i + 1, InlineTokenKind::SyntaxDim));
                if i + 1 < close {
                    spans.push((i + 1..close, InlineTokenKind::Code));
                }
                spans.push((close..close + 1, InlineTokenKind::SyntaxDim));
                i = close + 1;
                continue;
            }
        }

        // 1b. Inline math: $expr$
        if bytes[i] == b'$' && (i + 1 < len && bytes[i + 1] != b'$' && bytes[i + 1] != b' ') {
            if let Some(rel_end) = line[i + 1..].find('$') {
                let close = i + 1 + rel_end;
                if rel_end > 0 && !line[i + 1..close].ends_with(' ') {
                    spans.push((i..i + 1, InlineTokenKind::SyntaxDim));
                    spans.push((i + 1..close, InlineTokenKind::Math));
                    spans.push((close..close + 1, InlineTokenKind::SyntaxDim));
                    i = close + 1;
                    continue;
                }
            }
        }

        // 2. Bold: **text**
        if i + 1 < len && &bytes[i..i + 2] == b"**" {
            if let Some(rel_end) = line[i + 2..].find("**") {
                if rel_end > 0 {
                    let close = i + 2 + rel_end;
                    spans.push((i..i + 2, InlineTokenKind::SyntaxDim));
                    spans.push((i + 2..close, InlineTokenKind::Bold));
                    spans.push((close..close + 2, InlineTokenKind::SyntaxDim));
                    i = close + 2;
                    continue;
                }
            }
        }

        // 3. Strikethrough: ~~text~~
        if i + 1 < len && &bytes[i..i + 2] == b"~~" {
            if let Some(rel_end) = line[i + 2..].find("~~") {
                if rel_end > 0 {
                    let close = i + 2 + rel_end;
                    spans.push((i..i + 2, InlineTokenKind::SyntaxDim));
                    spans.push((i + 2..close, InlineTokenKind::Strike));
                    spans.push((close..close + 2, InlineTokenKind::SyntaxDim));
                    i = close + 2;
                    continue;
                }
            }
        }

        // 4. Obsidian Wikilink / Embed: [[target]] or ![[img]]
        if (i + 1 < len && &bytes[i..i + 2] == b"[[")
            || (i + 2 < len && &bytes[i..i + 3] == b"![[")
        {
            let open_len = if bytes[i] == b'!' { 3 } else { 2 };
            if let Some(rel_end) = line[i + open_len..].find("]]") {
                if rel_end > 0 {
                    let close = i + open_len + rel_end;
                    spans.push((i..i + open_len, InlineTokenKind::SyntaxDim));
                    spans.push((i + open_len..close, InlineTokenKind::Link));
                    spans.push((close..close + 2, InlineTokenKind::SyntaxDim));
                    i = close + 2;
                    continue;
                }
            }
        }

        // 5. Markdown link / image: [text](url) or ![alt](path)
        if bytes[i] == b'[' || (i + 1 < len && &bytes[i..i + 2] == b"![") {
            let open_len = if bytes[i] == b'!' { 2 } else { 1 };
            if let Some(mid_rel) = line[i + open_len..].find("](") {
                let mid = i + open_len + mid_rel;
                if let Some(end_rel) = line[mid + 2..].find(')') {
                    let close = mid + 2 + end_rel;
                    spans.push((i..i + open_len, InlineTokenKind::SyntaxDim));
                    if i + open_len < mid {
                        spans.push((i + open_len..mid, InlineTokenKind::Link));
                    }
                    spans.push((mid..close + 1, InlineTokenKind::SyntaxDim));
                    i = close + 1;
                    continue;
                }
            }
        }

        // 6. Italic: *text* (avoid matching ** or list bullet)
        if bytes[i] == b'*' && (i + 1 < len && bytes[i + 1] != b'*' && bytes[i + 1] != b' ') {
            if let Some(rel_end) = line[i + 1..].find('*') {
                if rel_end > 0 {
                    let close = i + 1 + rel_end;
                    spans.push((i..i + 1, InlineTokenKind::SyntaxDim));
                    spans.push((i + 1..close, InlineTokenKind::Italic));
                    spans.push((close..close + 1, InlineTokenKind::SyntaxDim));
                    i = close + 1;
                    continue;
                }
            }
        }

        // 7. Inline #tag (preceded by start-of-line or whitespace)
        if bytes[i] == b'#'
            && (i == 0 || bytes[i - 1].is_ascii_whitespace())
            && i + 1 < len
            && !bytes[i + 1].is_ascii_whitespace()
            && bytes[i + 1] != b'#'
        {
            let mut end = i + 1;
            for (off, ch) in line[i + 1..].char_indices() {
                if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/') {
                    end = i + 1 + off + ch.len_utf8();
                } else {
                    break;
                }
            }
            if end > i + 1 {
                spans.push((i..end, InlineTokenKind::Tag));
                i = end;
                continue;
            }
        }

        // Advance cleanly by one UTF-8 character
        let ch_len = line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }

    spans
}

/// Inspect a fenced code block (e.g. ```` ```markdown ````, ```` ```table ````, or bare ```` ``` ````)
/// and, when it contains a Markdown pipe table (or ASCII `+---+---+` grid table), return the parsed
/// `MdBlock` sequence so the AI Chat UI can render nested tables properly instead of raw pipes.
pub fn extract_nested_markdown_blocks_if_table(language: &str, code: &str) -> Option<Vec<MdBlock>> {
    let lang = language.trim().to_ascii_lowercase();
    let allowed_lang = matches!(
        lang.as_str(),
        "" | "md" | "markdown" | "gfm" | "table" | "text" | "txt" | "plain" | "plaintext"
    );
    if !allowed_lang {
        return None;
    }

    // Dedent common leading spaces so indented tables inside ``` blocks parse cleanly
    let min_indent = code
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.bytes().take_while(|&b| b == b' ').count())
        .min()
        .unwrap_or(0);
    let dedented: String = code
        .lines()
        .map(|l| {
            if l.len() >= min_indent && l.as_bytes()[..min_indent].iter().all(|&b| b == b' ') {
                &l[min_indent..]
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n");

    let blocks = parse_markdown_blocks(&dedented);
    if blocks.iter().any(|b| matches!(b, MdBlock::Table { .. })) {
        return Some(blocks);
    }

    // Fallback: parse ASCII grid tables (`+---+---+` / `| a | b |`)
    if let Some(table) = parse_ascii_grid_table(&dedented) {
        return Some(vec![table]);
    }
    None
}

fn parse_ascii_grid_table(raw: &str) -> Option<MdBlock> {
    let lines: Vec<&str> = raw
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() < 3 {
        return None;
    }
    let is_border = |l: &str| {
        (l.starts_with('+') || l.starts_with('┌') || l.starts_with('├') || l.starts_with('└'))
            && l.chars()
                .all(|c| matches!(c, '+' | '-' | '=' | '┌' | '┬' | '┐' | '├' | '┼' | '┤' | '└' | '┴' | '┘' | '─' | '═' | ' '))
    };
    let split_row = |l: &str| -> Option<Vec<String>> {
        let sep = if l.contains('│') { '│' } else if l.contains('|') { '|' } else { return None };
        let trimmed = l.trim_matches(sep);
        let cells: Vec<String> = trimmed.split(sep).map(|c| c.trim().to_string()).collect();
        if cells.len() >= 2 { Some(cells) } else { None }
    };

    if !lines.iter().any(|l| is_border(l)) {
        return None;
    }
    let mut data_rows: Vec<Vec<String>> = Vec::new();
    for l in &lines {
        if is_border(l) {
            continue;
        }
        if let Some(cells) = split_row(l) {
            data_rows.push(cells);
        } else {
            return None;
        }
    }
    if data_rows.len() < 2 {
        return None;
    }
    let headers = data_rows.remove(0);
    Some(MdBlock::Table {
        headers,
        rows: data_rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_yaml_frontmatter_and_tags() {
        let doc = "---\ntitle: MiD Architecture\nstatus: in-progress\ntags:\n  - gpui\n  - rust/native\n---\n# Hello\nBody with #design and #todo/urgent.\n```rust\n// #not-a-tag\n```\n";
        let (fm, body) = split_frontmatter(doc);
        let fm = fm.expect("frontmatter should exist");
        assert_eq!(fm.title.as_deref(), Some("MiD Architecture"));
        assert_eq!(fm.tags, vec!["gpui", "rust/native"]);
        assert!(body.starts_with("# Hello"));

        let all_tags = extract_all_tags(doc);
        assert!(all_tags.contains(&"gpui".to_string()));
        assert!(all_tags.contains(&"rust/native".to_string()));
        assert!(all_tags.contains(&"design".to_string()));
        assert!(all_tags.contains(&"todo/urgent".to_string()));
        assert!(!all_tags.contains(&"not-a-tag".to_string()));
    }

    #[test]
    fn parses_obsidian_image_embeds_and_tasks() {
        let md = "# Title\n\n![[assets/shot.png|Architecture]]\n\n- [ ] Build editor\n- [x] Setup GPUI\n";
        let blocks = parse_markdown_blocks(md);
        assert!(blocks.iter().any(|b| matches!(b, MdBlock::Image { path, alt } if path == "assets/shot.png" && alt == "Architecture")));
        assert!(blocks.iter().any(|b| matches!(b, MdBlock::ListItem { checked: Some(false), .. })));
        assert!(blocks.iter().any(|b| matches!(b, MdBlock::ListItem { checked: Some(true), .. })));
    }

    #[test]
    fn toggles_markdown_checkbox() {
        let md = "- [ ] First\n- [x] Second\n";
        let next = toggle_checkbox_at(md, 0).unwrap();
        assert_eq!(next, "- [x] First\n- [x] Second\n");
    }

    #[test]
    fn parses_tables_strikethrough_wikilinks_and_syntax_lines() {
        let md = "---\ntitle: Spec\n---\n# Heading\n\nSee [[Architecture|Arch]] and ~~old~~ #rust.\n\n| Col A | Col B |\n| --- | --- |\n| 1 | 2 |\n\n```rust\nlet x = 1;\n```\n";
        let (fm, body) = split_frontmatter(md);
        assert!(fm.is_some());
        let blocks = parse_markdown_blocks(body);

        assert!(blocks.iter().any(|b| matches!(
            b,
            MdBlock::Table { headers, rows }
            if headers == &vec!["Col A".to_string(), "Col B".to_string()]
                && rows == &vec![vec!["1".to_string(), "2".to_string()]]
        )));

        assert!(blocks.iter().any(|b| match b {
            MdBlock::Paragraph(inlines) => {
                inlines.iter().any(|i| matches!(i, MdInline::WikiLink { target, alias } if target == "Architecture" && alias == "Arch"))
                    && inlines.iter().any(|i| matches!(i, MdInline::Strikethrough(s) if s == "old"))
                    && inlines.iter().any(|i| matches!(i, MdInline::Tag(t) if t == "#rust"))
            }
            _ => false,
        }));

        let lines: Vec<String> = md.lines().map(|l| l.to_string()).collect();
        let syntax = compute_line_syntax(&lines, true);
        assert_eq!(syntax[0], LineSyntaxKind::FrontmatterFence);
        assert_eq!(syntax[1], LineSyntaxKind::FrontmatterKey);
        assert_eq!(syntax[2], LineSyntaxKind::FrontmatterFence);
        assert_eq!(syntax[3], LineSyntaxKind::Heading(1));
        assert_eq!(syntax[11], LineSyntaxKind::CodeFence);
        assert_eq!(syntax[12], LineSyntaxKind::CodeBody);
    }

    #[test]
    fn parses_inline_editor_syntax_spans_with_cjk() {
        let line = "## 标题 **加粗** *斜体* `code` ~~删除~~ [[笔记]] #标签";
        let spans = parse_inline_syntax_spans(line);
        // Must be strictly sorted, non-overlapping, and on valid UTF-8 char boundaries
        let mut prev_end = 0;
        for (r, _) in &spans {
            assert!(r.start >= prev_end);
            assert!(r.start < r.end);
            assert!(line.is_char_boundary(r.start));
            assert!(line.is_char_boundary(r.end));
            prev_end = r.end;
        }
        assert!(spans.iter().any(|(r, k)| *k == InlineTokenKind::Bold && &line[r.clone()] == "加粗"));
        assert!(spans.iter().any(|(r, k)| *k == InlineTokenKind::Italic && &line[r.clone()] == "斜体"));
        assert!(spans.iter().any(|(r, k)| *k == InlineTokenKind::Code && &line[r.clone()] == "code"));
        assert!(spans.iter().any(|(r, k)| *k == InlineTokenKind::Strike && &line[r.clone()] == "删除"));
        assert!(spans.iter().any(|(r, k)| *k == InlineTokenKind::Link && &line[r.clone()] == "笔记"));
        assert!(spans.iter().any(|(r, k)| *k == InlineTokenKind::Tag && &line[r.clone()] == "#标签"));
        assert_eq!(
            extract_line_image_ref("![shot](assets/demo.png)").as_deref(),
            Some("assets/demo.png")
        );
        assert_eq!(
            extract_line_image_ref("![[assets/pic.png|400]]").as_deref(),
            Some("assets/pic.png")
        );
    }

    #[test]
    fn updates_and_removes_yaml_frontmatter_fields_cleanly() {
        let doc = "# Hello\nBody text\n";
        let fields = vec![
            YamlField {
                key: "title".into(),
                value: YamlDisplayValue::Scalar("My Note".into()),
            },
            YamlField {
                key: "tags".into(),
                value: YamlDisplayValue::List(vec!["rust".into(), "笔记".into()]),
            },
        ];
        let updated = update_frontmatter_fields(doc, &fields);
        let (fm, body) = split_frontmatter(&updated);
        let fm = fm.expect("frontmatter should be created");
        assert_eq!(fm.title.as_deref(), Some("My Note"));
        assert_eq!(fm.tags, vec!["rust", "笔记"]);
        assert!(body.contains("# Hello"));
        assert!(body.contains("Body text"));

        let cleared = update_frontmatter_fields(&updated, &[]);
        assert!(split_frontmatter(&cleared).0.is_none());
        assert!(cleared.starts_with("# Hello"));
    }

    #[test]
    fn parses_inline_and_block_math_and_visual_tables() {
        let md = "Euler: $e^{i\\pi} + 1 = 0$\n\n$$\n\\sum_{i=1}^n x_i = \\frac{a}{b}\n$$\n\n| Name | Score |\n| --- | --- |\n| Alice | 98 |\n";
        let blocks = parse_markdown_blocks(md);
        assert!(blocks.iter().any(|b| matches!(b, MdBlock::MathBlock(t) if t.contains("\\sum"))));
        assert!(blocks.iter().any(|b| match b {
            MdBlock::Paragraph(inlines) => inlines
                .iter()
                .any(|i| matches!(i, MdInline::Math(m) if m == "e^{i\\pi} + 1 = 0")),
            _ => false,
        }));
        assert!(pretty_math_text("\\alpha + \\beta = \\frac{1}{2}").contains("α + β = (1)/(2)"));

        let lines: Vec<String> = md.lines().map(|l| l.to_string()).collect();
        let tables = find_table_blocks(&lines);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].headers, vec!["Name", "Score"]);
        assert_eq!(tables[0].rows, vec![vec!["Alice", "98"]]);

        let serialized = serialize_markdown_table(&tables[0].headers, &tables[0].rows);
        assert_eq!(
            serialized,
            vec![
                "| Name | Score |",
                "| --- | --- |",
                "| Alice | 98 |",
            ]
        );
    }

    #[test]
    fn extracts_tables_nested_inside_fenced_code_blocks() {
        let gfm = "  | Feature | Status |\n  | --- | --- |\n  | Sync | Done |\n";
        let blocks = extract_nested_markdown_blocks_if_table("markdown", gfm)
            .expect("should parse markdown table in fenced block");
        assert!(blocks.iter().any(|b| matches!(
            b,
            MdBlock::Table { headers, rows }
            if headers == &vec!["Feature".to_string(), "Status".to_string()]
                && rows == &vec![vec!["Sync".to_string(), "Done".to_string()]]
        )));

        // Bare ``` block with ASCII grid table
        let ascii = "+------+-------+\n| Key  | Value |\n+======+=======+\n| Mode | E2EE  |\n+------+-------+\n";
        let ascii_blocks = extract_nested_markdown_blocks_if_table("", ascii)
            .expect("should parse ASCII grid table in bare fenced block");
        assert!(ascii_blocks.iter().any(|b| matches!(
            b,
            MdBlock::Table { headers, rows }
            if headers == &vec!["Key".to_string(), "Value".to_string()]
                && rows == &vec![vec!["Mode".to_string(), "E2EE".to_string()]]
        )));

        // Real code languages (rust/python) must NOT be rewritten
        assert!(extract_nested_markdown_blocks_if_table("rust", gfm).is_none());
    }
}
