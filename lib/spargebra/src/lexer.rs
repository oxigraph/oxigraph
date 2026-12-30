//! Lexer for the SPARQL grammar i.e. ALL_CAPS rules

use chumsky::span::{SimpleSpan, Spanned, WrappingSpan};
use logos::Logos;
use std::fmt;

pub fn lex_sparql(slice: &str) -> Vec<Spanned<Token<'_>>> {
    Token::lexer(slice)
        .spanned()
        .map(|(token, span)| {
            SimpleSpan::from(span.clone())
                .make_wrapped(token.unwrap_or_else(|()| Token::Error(&slice[span])))
        })
        .collect()
}

#[derive(Logos, Debug, Clone, Copy, PartialEq, Eq)]
#[logos(subpattern ws = r"[ \t\r\n]")]
#[logos(skip r"(?:(?&ws)|#[^\r\n]*)+")]
#[logos(subpattern hex = r"[0-9A-Fa-f]")]
#[logos(subpattern echar = r#"\\[tbnrf\\"']"#)]
#[logos(subpattern uchar = r"\\u(?&hex){4}|\\U(?&hex){8}")]
#[logos(subpattern integer = r"[0-9]+")]
#[logos(subpattern decimal = r"[0-9]*\.[0-9]+")]
#[logos(subpattern exponent = r"[eE][+-]?[0-9]+")]
#[logos(subpattern double = r"(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?&exponent)")]
#[logos(subpattern pn_chars_base = r"[A-Za-z\u{00C0}-\u{00D6}\u{00D8}-\u{00F6}\u{00F8}-\u{02FF}\u{0370}-\u{037D}\u{037F}-\u{1FFF}\u{200C}-\u{200D}\u{2070}-\u{218F}\u{2C00}-\u{2FEF}\u{3001}-\u{D7FF}\u{F900}-\u{FDCF}\u{FDF0}-\u{FFFD}\u{10000}-\u{EFFFF}]")]
#[logos(subpattern pn_chars_u = r"(?&pn_chars_base)|_")]
#[logos(subpattern varname = r"(?:(?&pn_chars_u)|[0-9])(?:(?&pn_chars_u)|[0-9\u{00B7}\u{0300}-\u{036F}\u{203F}-\u{2040}])*")]
#[logos(subpattern pn_chars = r"(?&pn_chars_u)|[-0-9\u{00B7}\u{0300}-\u{036F}\u{203F}-\u{2040}]")]
#[logos(subpattern pn_prefix = r"(?&pn_chars_base)(?:(?:(?&pn_chars)|\.)*(?&pn_chars))?")]
#[logos(subpattern pname_ns = r"(?&pn_prefix)?:")]
#[logos(subpattern percent = r"%(?&hex){2}")]
#[logos(subpattern pn_local_esc = r"\\[_~.\-!$&'()*+,;=/?#@%]")]
#[logos(subpattern plx = r"(?&percent)|(?&pn_local_esc)")]
#[logos(subpattern pn_local = r"(?:(?&pn_chars_u)|[:0-9]|(?&plx))(?:(?:(?&pn_chars)|[.:]|(?&plx))*(?:(?&pn_chars)|:|(?&plx)))?")]
pub enum Token<'a> {
    #[regex(r#"<(?:[^<>"{}|^`\\\u{00}-\u{20}]|(?&uchar))*>"#)]
    IriRef(&'a str),
    #[regex(r"(?&pname_ns)(?&pn_local)")]
    PnameLn(&'a str),
    #[regex(r"(?&pname_ns)")]
    PnameNs(&'a str),
    #[regex(r"_:(?:(?&pn_chars_u)|[0-9])(?:(?:(?&pn_chars)|\.)*(?&pn_chars))?")]
    BlankNodeLabel(&'a str),
    #[regex(r"'(?:[^'\\\r\n]|(?&echar)|(?&uchar))*'")]
    StringLiteral1(&'a str),
    #[regex(r#""(?:[^"\\\r\n]|(?&echar)|(?&uchar))*""#)]
    StringLiteral2(&'a str),
    #[regex(r"'''(?:'{0,2}(?:[^'\\]|(?&echar)|(?&uchar)))*'''")]
    StringLiteralLong1(&'a str),
    #[regex(r#""""(?:"{0,2}(?:[^"\\]|(?&echar)|(?&uchar)))*""""#)]
    StringLiteralLong2(&'a str),
    #[regex("@[a-zA-Z]+(-[a-zA-Z0-9]+)*(--[a-zA-Z]+)?")]
    LangDir(&'a str),
    #[regex(r"(?&integer)")]
    Integer(&'a str),
    #[regex(r"(?&decimal)")]
    Decimal(&'a str),
    #[regex(r"(?&double)")]
    Double(&'a str),
    #[regex(r"\+(?&integer)")]
    IntegerPositive(&'a str),
    #[regex(r"\+(?&decimal)")]
    DecimalPositive(&'a str),
    #[regex(r"\+(?&double)")]
    DoublePositive(&'a str),
    #[regex(r"-(?&integer)")]
    IntegerNegative(&'a str),
    #[regex(r"-(?&decimal)")]
    DecimalNegative(&'a str),
    #[regex(r"-(?&double)")]
    DoubleNegative(&'a str),
    #[regex(r"\?(?&varname)")]
    #[regex(r"\$(?&varname)")]
    Var(&'a str),
    #[regex("[a-zA-Z][a-zA-Z0-9]*(_[a-zA-Z0-9]+)*")]
    Keyword(&'a str),
    #[token("<<(")]
    #[token(")>>")]
    #[token("||")]
    #[token("&&")]
    #[token("^^")]
    #[token("<=")]
    #[token(">=")]
    #[token("!=")]
    #[token("<<")]
    #[token(">>")]
    #[token("{|")]
    #[token("|}")]
    #[token("{")]
    #[token("}")]
    #[token("[")]
    #[token("]")]
    #[token("(")]
    #[token(")")]
    #[token(";")]
    #[token(",")]
    #[token(".")]
    #[token("+")]
    #[token("-")]
    #[token("*")]
    #[token("/")]
    #[token("<")]
    #[token(">")]
    #[token("=")]
    #[token("!")]
    #[token("^")]
    #[token("|")]
    #[token("~")]
    #[token("?")]
    Operator(&'a str),
    Error(&'a str),
}

impl fmt::Display for Token<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IriRef(v)
            | Self::PnameLn(v)
            | Self::PnameNs(v)
            | Self::BlankNodeLabel(v)
            | Self::StringLiteral1(v)
            | Self::StringLiteral2(v)
            | Self::StringLiteralLong1(v)
            | Self::StringLiteralLong2(v)
            | Self::LangDir(v)
            | Self::Var(v)
            | Self::Integer(v)
            | Self::Decimal(v)
            | Self::Double(v)
            | Self::IntegerPositive(v)
            | Self::DecimalPositive(v)
            | Self::DoublePositive(v)
            | Self::IntegerNegative(v)
            | Self::DecimalNegative(v)
            | Self::DoubleNegative(v)
            | Self::Keyword(v)
            | Self::Operator(v)
            | Self::Error(v) => f.write_str(v),
        }
    }
}
