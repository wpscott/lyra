//! Just enough XML to read lyrics.
//!
//! Lyric documents are not always well-formed, so nothing here can fail: what
//! cannot be read is left out or left as it is.

/// One piece of markup.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    /// What stands between two tags, entities and all.
    Text(&'a str),
    /// `<name attrs>`, or `<name attrs/>` when `empty`.
    Open {
        name: &'a str,
        attrs: &'a str,
        empty: bool,
    },
    /// `</name>`
    Close(&'a str),
}

/// Split markup into tags and text, leaving out comments and declarations.
pub(crate) fn tokens(markup: &str) -> Tokens<'_> {
    Tokens { rest: markup }
}

pub(crate) struct Tokens<'a> {
    rest: &'a str,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let Some(markup) = self.rest.strip_prefix('<') else {
                let end = self.rest.find('<').unwrap_or(self.rest.len());
                let (text, rest) = self.rest.split_at(end);
                self.rest = rest;
                return (!text.is_empty()).then_some(Token::Text(text));
            };
            if let Some(comment) = markup.strip_prefix("!--") {
                self.rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
                continue;
            }
            let Some((tag, rest)) = markup.split_once('>') else {
                // A tag that never ends is the end of the document.
                self.rest = "";
                return None;
            };
            self.rest = rest;
            if tag.starts_with(['!', '?']) {
                continue;
            }
            if let Some(name) = tag.strip_prefix('/') {
                return Some(Token::Close(name.trim()));
            }
            let empty = tag.ends_with('/');
            let tag = tag.trim_end_matches('/');
            let name_end = tag.find(char::is_whitespace).unwrap_or(tag.len());
            let (name, attrs) = tag.split_at(name_end);
            return Some(Token::Open { name, attrs, empty });
        }
    }
}

/// Replace `&amp;`, `&#8217;`, `&#x27;` and their like with what they stand for.
pub(crate) fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // The longest one that means anything is `&#1114111;`.
        let end = rest.bytes().take(12).position(|byte| byte == b';');
        match end.and_then(|end| Some((end, entity(&rest[1..end])?))) {
            Some((end, ch)) => {
                out.push(ch);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return char::from_u32(code.ok()?).filter(|ch| *ch != '\0');
    }
    Some(match name {
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "amp" => '&',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_splits_into_tags_and_text() {
        let markup = r#"a<?xml x?><b c="1"><!-- > --><br/></ b >&amp;<unfinished"#;
        let found: Vec<Token> = tokens(markup).collect();
        assert_eq!(
            found,
            [
                Token::Text("a"),
                Token::Open {
                    name: "b",
                    attrs: r#" c="1""#,
                    empty: false
                },
                Token::Open {
                    name: "br",
                    attrs: "",
                    empty: true
                },
                Token::Close("b"),
                Token::Text("&amp;"),
            ]
        );
    }

    #[test]
    fn entities_stand_for_one_character() {
        assert_eq!(
            decode_entities("&lt;&gt;&quot;&apos;&amp;&#39;&#8217;&#x2019;&#X27;"),
            "<>\"'&'’’'"
        );
        // Decoded once, so an escaped entity stays readable.
        assert_eq!(decode_entities("&amp;lt;"), "&lt;");
        for text in [
            "&",
            "a & b;",
            "&nope;",
            "&#xD800;",
            "&#0;",
            "&#;",
            "&暖;",
            "&#99999999999;",
        ] {
            assert_eq!(decode_entities(text), text);
        }
    }
}
