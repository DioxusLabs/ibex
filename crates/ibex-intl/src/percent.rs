//! The percent patterns of CLDR.
//!
//! @ref LLP 0005.005#2-deterministic-hostenv-complete-date-unicode-p-and-opt-in-icu4x-intl — percent data of ICU4X

use crate::currency::load;
use icu_experimental::dimension::provider::percent::DecimalPercentV1;
use icu_locale::{Locale, subtags::language};
use icu_provider::prelude::*;

/// The patterns that join the percent sign to a number.
pub(crate) struct PercentPatterns {
    patterns: DataPayload<DecimalPercentV1>,
    /// The sign that replaces the one in the patterns.
    sign: Option<&'static str>,
}

impl PercentPatterns {
    /// `zero` is the digit zero of the numbering system.
    pub fn try_new(locale: &Locale, zero: &str) -> Result<Self, DataError> {
        let data_locale = DecimalPercentV1::make_locale(locale.into());
        let patterns = load(DataIdentifierBorrowed::for_locale(&data_locale))?.payload;
        // CLDR has another sign for the two sets of Arabic digits, but ICU4X 0.7 has only the one
        // for Latin digits (unicode-org/icu4x#8896).
        let sign = match zero {
            "\u{660}" if locale.id.language == language!("ckb") => Some("\u{a0}\u{66a}"),
            "\u{660}" => Some("\u{66a}\u{61c}"),
            "\u{6f0}" => Some("\u{66a}"),
            _ => None,
        };
        Ok(Self { patterns, sign })
    }

    /// Join the percent sign and `minus`, which is empty for a positive value, to `number`.
    pub fn apply(&self, minus: &str, number: &str) -> String {
        let patterns = self.patterns.get();
        let text = if minus.is_empty() {
            patterns.unsigned_pattern.interpolate_to_string([number])
        } else {
            let values = (number, minus);
            patterns.signed_pattern.interpolate_to_string(values)
        };
        match self.sign {
            // For Latin digits `ar` has direction marks around the sign, and `ar-SA` has U+066A.
            Some(sign) => text
                .replace("\u{200e}%\u{200e}", "%")
                .replace(['%', '\u{66a}'], sign),
            None => text,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{NumberFormatOptions, NumberFormatter, NumberStyle};

    #[test]
    fn formats_percentages_like_node() {
        // The values come from Node 26, which has the same CLDR version.
        let percentages = [
            ("en-US", 12.34, "1,234%"),
            ("en-US", f64::NAN, "NaN%"),
            ("pl-PL", -12.34, "-1234%"),
            ("de-DE", f64::NEG_INFINITY, "-∞\u{a0}%"),
            ("cs-CZ", 12.34, "1\u{a0}234\u{a0}%"),
            ("tr-TR", -12.34, "-%1.234"),
            ("eu", -12.34, "\u{2212}%\u{a0}1.234"),
            ("blo", -0.05, "%\u{a0}-5"),
            ("sv-SE", -12.34, "\u{2212}1\u{a0}234\u{a0}%"),
            ("ar", -12.34, "\u{200e}-1,234\u{200e}%\u{200e}"),
            ("ar-EG", -12.34, "\u{61c}-١٬٢٣٤\u{66a}\u{61c}"),
            ("ckb", -12.34, "\u{200f}-١٬٢٣٤\u{a0}\u{66a}"),
            ("ar-SA", 12.34, "١٬٢٣٤\u{66a}\u{61c}"),
            ("fa-IR", -12.34, "\u{200e}\u{2212}۱٬۲۳۴\u{66a}"),
            ("fa-IR-u-nu-latn", 12.34, "1,234%"),
        ];
        for (locale, value, expected) in percentages {
            let options = NumberFormatOptions {
                style: NumberStyle::Percent,
                ..Default::default()
            };
            let format = NumberFormatter::try_new(&[locale.into()], &"en-US", options).unwrap();
            assert_eq!(format.format(value), expected, "{locale} {value}");
        }
    }
}
