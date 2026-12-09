//! Script folding for the comparisons that must not care whether a word was
//! written in traditional or simplified characters.
//!
//! The dictionary keeps the word exactly as the text wrote it, because that is
//! what the card shows. Lookups are different: a model may answer a traditional
//! word in simplified characters, and a slicer may cut a traditional word into
//! its simplified lexemes. Folding both sides to simplified makes those
//! comparisons agree without changing what the archive displays.

use std::borrow::Cow;

/// The simplified form of `text`, for a lookup that should match either
/// script.
///
/// A string that is already simplified (or has no Chinese at all) comes back
/// borrowed and unchanged, so the common case allocates nothing.
pub fn lookup_key(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let simplified = hanconv::t2s(text);
    if simplified == text {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(simplified)
    }
}

#[cfg(test)]
mod tests {
    use super::lookup_key;

    #[test]
    fn both_scripts_fold_to_the_same_lookup_key() {
        let traditional = "這個學生說他學習中國的語言和詞彙，關係很重要。";
        let simplified = "这个学生说他学习中国的语言和词汇，关系很重要。";
        assert_eq!(lookup_key(traditional), simplified);
        assert_eq!(lookup_key(simplified), simplified);
    }

    #[test]
    fn variant_traditional_forms_fold_too() {
        // 裏/説/爲/麽 are the less common variants of 裡/說/為/麼.
        assert_eq!(lookup_key("這裏爲什麽"), "这里为什么");
    }

    #[test]
    fn an_unchanged_string_is_borrowed() {
        assert!(matches!(
            lookup_key("学习中文"),
            std::borrow::Cow::Borrowed(_)
        ));
        assert!(matches!(lookup_key("hello"), std::borrow::Cow::Borrowed(_)));
    }
}
