//! Text for an item's relations (kb/ADR-0031): the item link name as the command line spells it, the line that
//! tells a `follows` from a blocker, and the `relations:` and `web links:` blocks of `show`, `story context` and
//! `link ls`.
use crate::glyphs::{Level, mark};
use crate::terminal::line;
use reeve_protocol::*;
use std::fmt::Write;

/// Clap's parser for an item link name. Blocking is not an item link (kb/ADR-0031 R2), so the words people try
/// for it (`reeve_protocol::is_blocking_word`, the one list) are answered with where blocking lives.
pub fn parse_link_name(s: &str) -> Result<ItemLinkType, String> {
    if is_blocking_word(s) {
        return Err(
            "blocking is not an item link: use `reeve story block <KEY> --by <OTHER>`".into(),
        );
    }
    ItemLinkType::from_cli(s).ok_or_else(|| {
        let [first, second, last] = ItemLinkType::ALL.map(ItemLinkType::cli);
        format!("`{s}` is not an item link name: use {first}, {second} or {last}")
    })
}

/// What `link add` says after an item link was added, when there is something to say: for a `follows` between two
/// stories, that the link is informational (the protocol's sentence, and its condition), and how to hold the story
/// back if that was meant. `story` is the item that follows and `other` the one it follows, each with its level.
pub fn not_a_blocker(
    link_type: ItemLinkType,
    (story_level, story): (ItemType, &Key),
    (other_level, other): (ItemType, &Key),
) -> Option<String> {
    reeve_protocol::follows_is_informational(link_type, story_level, other_level, story).map(
        |sentence| format!("{sentence} To hold it back: `reeve story block {story} --by {other}`."),
    )
}

/// A story's blocker as the block prints it: its key, and the story itself when the caller has it (`story
/// context` does; `story show` has only the keys of `blocked_by`).
pub struct BlockerLine<'a> {
    pub key: &'a Key,
    pub detail: Option<&'a StoryDto>,
}

const BLOCKED_BY: &str = "blocked by";

/// The `relations:` block: blockers first (stories only), under their own `blocked by` label, then the item links
/// in the order the server sent them. The block lists; it makes no claim about readiness. A blocker in testing or
/// done, or one of the same owner, is listed and holds nothing back (kb/ADR-0027 R5), and whether one currently
/// holds the story back is what the readiness reasons say (`story context`'s first lines), never this block: the
/// CLI derives no readiness. Labels are padded to the longest one shown. None when there is nothing to show. Every
/// key carries its level's glyph, like every key in text output.
pub fn relations(blockers: &[BlockerLine<'_>], links: &[ItemLinkDto]) -> Option<String> {
    if blockers.is_empty() && links.is_empty() {
        return None;
    }
    let width = links
        .iter()
        .map(|l| line(&l.label).chars().count())
        .chain(blockers.iter().map(|_| BLOCKED_BY.len()))
        .max()
        .unwrap_or(0);
    let mut out = String::from("relations:");
    for b in blockers {
        let what = match b.detail {
            Some(s) => format!(
                "{} {} ({}, {})",
                mark(Level::of_kind(s.kind), b.key),
                line(&s.title),
                crate::render::state_phrase(s.delivery),
                s.owner.as_deref().map(line).unwrap_or("no owner".into())
            ),
            None => mark(Level::Story, b.key),
        };
        let _ = write!(out, "\n  {BLOCKED_BY:<width$}  {what}");
    }
    for l in links {
        let _ = write!(
            out,
            "\n  {:<width$}  {} {}",
            line(&l.label),
            mark(Level::of_item(l.item.level), &l.item.key),
            line(&l.item.title)
        );
    }
    Some(out)
}

/// What `reeve link ls` prints: the relations block, then the web links block.
pub fn listing(v: &LinkListingDto) -> String {
    let blocks: Vec<String> = [relations(&[], &v.links), web_links(&v.web_links)]
        .into_iter()
        .flatten()
        .collect();
    if blocks.is_empty() {
        "no item links or web links".into()
    } else {
        blocks.join("\n")
    }
}

/// The `web links:` block: one list item per web link (`- `, a container, so a title cannot start a heading, a fence or
/// an HTML block of the context document, GRA-994), title then URL, oldest first as the server sent them, each with
/// its control characters escaped (`terminal::line`). None when there are none. Every text form of a web link is
/// this block: `link ls`, `show`, `story context` and the answers of `link add --url` and `link rm --url`.
pub fn web_links(links: &[WebLinkDto]) -> Option<String> {
    if links.is_empty() {
        return None;
    }
    let mut out = String::from("web links:");
    for l in links {
        let title = literal(&line(&l.title));
        let _ = write!(out, "\n  - {title}  {}", line(&l.url));
    }
    Some(out)
}

/// A one-line value as literal inline text at the start of a list item: a leading marker that would open a block
/// inside the item gets a backslash, which CommonMark reads as that character. Only a marker's shape counts (GRA-994):
/// a list or task marker followed by a space or the title's end (the URL follows after two spaces), an ordered-list
/// number's `.` or `)` likewise, a heading's `#`s likewise, a quote's `>`, three backticks or tildes, an HTML tag's
/// `<`, a thematic break, and a `[` that starts `[ ]`-style task text or a link reference definition. So `- [ ] forged`
/// and `1. [ ] forged` draw no nested task item, while `1.2.3 release` and `#123` print as typed.
fn literal(title: &str) -> String {
    let body = title.trim_start_matches(' ');
    let (indent, body) = title.split_at(title.len() - body.len());
    let ends = |rest: &str| rest.is_empty() || rest.starts_with(' ');
    let digits = body.len() - body.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let hashes = body.len() - body.trim_start_matches('#').len();
    let run = |c: char| body.len() - body.trim_start_matches(c).len();
    let thematic = ['-', '*', '_'].into_iter().any(|m| {
        body.chars().all(|c| c == m || c == ' ') && body.chars().filter(|&c| c == m).count() >= 3
    });
    let task = {
        let mut cs = body.chars();
        cs.next() == Some('[')
            && matches!(cs.next(), Some(' ' | 'x' | 'X'))
            && cs.next() == Some(']')
            && ends(cs.as_str())
    };
    let at = if (1..=9).contains(&digits)
        && body[digits..].starts_with(['.', ')'])
        && ends(&body[digits + 1..])
    {
        digits
    } else if thematic
        || (body.starts_with(['-', '+', '*']) && ends(&body[1..]))
        || ((1..=6).contains(&hashes) && ends(&body[hashes..]))
        || body.starts_with('>')
        || run('`') >= 3
        || run('~') >= 3
        || (body.starts_with('<')
            && body[1..]
                .starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')))
        || task
        || (body.starts_with('[') && body.contains("]:"))
    {
        0
    } else {
        return title.to_string();
    };
    format!("{indent}{}\\{}", &body[..at], &body[at..])
}

/// Whether a URL as a person typed it names a stored web link. The stored form is the server's URL parser's
/// serialisation, so the typed one is parsed the same way first; text the parser refuses is compared as typed.
pub fn same_url(typed: &str, stored: &str) -> bool {
    let typed = typed.trim();
    typed == stored || url::Url::parse(typed).is_ok_and(|u| u.as_str() == stored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web(id: i64, title: &str, url: &str) -> WebLinkDto {
        WebLinkDto {
            id,
            title: title.into(),
            url: url.into(),
        }
    }

    #[test]
    fn web_links_print_title_then_url_and_nothing_when_there_are_none() {
        assert_eq!(web_links(&[]), None);
        assert_eq!(
            web_links(&[
                web(1, "Scenario page", "https://example.com/wiki/scenario"),
                web(2, "Board", "http://example.com/board"),
            ])
            .as_deref(),
            Some(
                "web links:\n  - Scenario page  https://example.com/wiki/scenario\n  - Board  http://example.com/board"
            )
        );
    }

    /// A title or a URL from a server that stored a control character (a row older than the server's refusal, or
    /// another server) is printed with it escaped: the terminal shows the text and runs none of it.
    #[test]
    fn a_control_character_in_a_web_link_is_printed_escaped() {
        assert_eq!(
            web_links(&[web(
                1,
                "Report\u{1b}[2J\u{1b}[Hfake\noutput\ttab\0\u{9b}K\u{7f}",
                "http://example.com/a\u{1b}]0;x\u{7}\r"
            )])
            .as_deref(),
            Some(
                "web links:\n  - Report\\u{1b}[2J\\u{1b}[Hfake\\noutput\\ttab\\u{0}\\u{9b}K\\u{7f}  http://example.com/a\\u{1b}]0;x\\u{7}\\r"
            )
        );
    }

    /// A line or paragraph separator would start a line of its own, and a bidirectional control would reorder what
    /// follows it on the line, the URL printed after a title among it: each is printed escaped.
    #[test]
    fn a_line_separator_or_a_bidirectional_control_is_printed_escaped() {
        assert_eq!(
            web_links(&[web(1, "Report\u{202e}gnp.exe", "https://example.com/a")]).as_deref(),
            Some("web links:\n  - Report\\u{202e}gnp.exe  https://example.com/a")
        );
    }

    /// A title that only starts with a marker's character, not a marker's shape (a version number, an issue number,
    /// a negative number, emphasis, a comparison), prints with no backslash: `link ls` and `show` read as typed.
    #[test]
    fn an_ordinary_title_prints_without_backslashes() {
        for title in [
            "1.2.3 release",
            "#123",
            "#hashtag",
            "-1 degrees",
            "*bold* move",
            "+1 from QA",
            "[draft] Board",
            "[A] Board",
            "[1] Release",
            "<3 thanks",
            "> 2 weeks",
            "`code` notes",
            "=sum",
            "|pipe",
            "__init__",
            "~home",
        ] {
            let printed = web_links(&[web(1, title, "https://example.com/a")]).unwrap();
            let shown = printed.strip_prefix("web links:\n  - ").unwrap();
            let expected = format!("{title}  https://example.com/a");
            if title.starts_with('>') {
                // A quote marker opens a block with no space after it: always escaped.
                assert_eq!(shown, format!("\\{expected}"));
            } else {
                assert_eq!(shown, expected, "{title}");
            }
        }
    }

    #[test]
    fn a_typed_url_finds_its_stored_form() {
        let stored = "http://example.com/";
        for typed in [
            "http://example.com/",
            "HTTP://Example.COM",
            " http://example.com ",
            "http://example.com:80",
        ] {
            assert!(same_url(typed, stored), "{typed}");
        }
        for other in [
            "https://example.com/",
            "http://example.com/a",
            "example.com",
            "",
        ] {
            assert!(!same_url(other, stored), "{other}");
        }
    }

    #[test]
    fn the_listing_prints_both_blocks_or_says_there_is_nothing() {
        let follows = ItemLinkDto {
            link_type: ItemLinkType::Follows,
            direction: ItemLinkDirection::Out,
            label: "follows".into(),
            item: LinkedItemDto {
                key: "ABC-5".parse().unwrap(),
                level: ItemType::Epic,
                title: "Billing".into(),
            },
        };
        let both = LinkListingDto {
            links: vec![follows],
            web_links: vec![web(1, "Board", "http://example.com/board")],
        };
        assert_eq!(
            listing(&both),
            "relations:\n  follows  ■ ABC-5 Billing\nweb links:\n  - Board  http://example.com/board"
        );
        let only_web = LinkListingDto {
            links: vec![],
            web_links: both.web_links.clone(),
        };
        assert_eq!(
            listing(&only_web),
            "web links:\n  - Board  http://example.com/board"
        );
        let none = LinkListingDto {
            links: vec![],
            web_links: vec![],
        };
        assert_eq!(listing(&none), "no item links or web links");
    }

    #[test]
    fn a_name_is_spelled_with_a_hyphen_and_blocking_words_point_at_story_block() {
        assert_eq!(parse_link_name("follows"), Ok(ItemLinkType::Follows));
        assert_eq!(parse_link_name("duplicates"), Ok(ItemLinkType::Duplicates));
        assert_eq!(parse_link_name("relates-to"), Ok(ItemLinkType::RelatesTo));
        for blocking in [
            "blocks",
            "blocked-by",
            "blocked_by",
            "depends-on",
            "depends_on",
        ] {
            assert_eq!(
                parse_link_name(blocking),
                Err(
                    "blocking is not an item link: use `reeve story block <KEY> --by <OTHER>`"
                        .to_string()
                ),
                "{blocking}"
            );
        }
        for unknown in ["relates_to", "Follows", "precedes", ""] {
            assert_eq!(
                parse_link_name(unknown),
                Err(format!(
                    "`{unknown}` is not an item link name: use follows, duplicates or relates-to"
                )),
                "{unknown}"
            );
        }
    }

    #[test]
    fn the_informational_line_names_the_story_and_the_command_that_would_hold_it_back() {
        let (story, other): (Key, Key) = ("GRA-12".parse().unwrap(), "GRA-7".parse().unwrap());
        assert_eq!(
            not_a_blocker(
                ItemLinkType::Follows,
                (ItemType::Story, &story),
                (ItemType::Story, &other)
            )
            .as_deref(),
            Some(
                "Informational: this does not hold GRA-12 back. To hold it back: `reeve story block GRA-12 --by GRA-7`."
            )
        );
        // The CLI adds nothing of its own to the condition: no line for an epic's end or another name.
        assert_eq!(
            not_a_blocker(
                ItemLinkType::Follows,
                (ItemType::Story, &story),
                (ItemType::Epic, &other)
            ),
            None
        );
        assert_eq!(
            not_a_blocker(
                ItemLinkType::RelatesTo,
                (ItemType::Story, &story),
                (ItemType::Story, &other)
            ),
            None
        );
    }

    /// `reeve link ls`: an item link's label and title and a web link's title and URL, each on its row.
    #[test]
    fn a_listings_text_stays_on_its_rows() {
        use crate::hostile::{Paths, assert_one_line, assert_shown};
        let v = LinkListingDto {
            links: vec![ItemLinkDto {
                link_type: ItemLinkType::Follows,
                direction: ItemLinkDirection::Out,
                label: "follows".into(),
                item: LinkedItemDto {
                    key: "ABC-5".parse().unwrap(),
                    level: ItemType::Epic,
                    title: "Billing".into(),
                },
            }],
            web_links: vec![web(1, "Board", "http://example.com/board")],
        };
        assert_shown(
            &assert_one_line(&v, &Paths::none(), listing),
            &[
                "/links/0/label",
                "/links/0/item/title",
                "/web_links/0/title",
                "/web_links/0/url",
            ],
        );
    }
}
