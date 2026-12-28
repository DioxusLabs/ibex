//! The symbols, patterns, separators and fraction digits of currencies.
//!
//! ICU4X has a `CurrencyFormatter`, but it always uses the default fraction digits and grouping of
//! the currency. So this module reads the same CLDR data and leaves the number to the caller.
//!
//! @ref LLP 0005.005#2-deterministic-hostenv-complete-date-unicode-p-and-opt-in-icu4x-intl — currency data of ICU4X

use icu_decimal::provider::{DecimalDigitsV1, DecimalSymbolsV1};
use icu_decimal::{
    DecimalFormatter, DecimalFormatterPreferences, options::DecimalFormatterOptions,
};
use icu_experimental::dimension::currency::CurrencyType;
use icu_experimental::dimension::provider::currency::{
    essentials::CurrencyEssentialsV1,
    fractions::CurrencyFractionsV1,
    symbols::{CurrencyDecimalSymbolsV1, CurrencySymbolsV1},
};
use icu_experimental::provider::Baked;
use icu_locale::{
    Locale,
    fallback::LocaleFallbacker,
    locale,
    subtags::{language, region},
};
use icu_provider::prelude::*;

/// The number of fraction digits that CLDR gives for a currency.
pub(crate) fn fraction_digits(currency: CurrencyType) -> u8 {
    DataProvider::<CurrencyFractionsV1>::load(&Baked, DataRequest::default())
        .map_or(2, |res| res.payload.get().resolve(currency).digits)
}

/// The symbol of a currency in a locale, and the patterns that join it to a number.
pub(crate) struct CurrencyPatterns {
    patterns: DataPayload<CurrencyEssentialsV1>,
    symbol: String,
    /// The symbol with the space that the pattern does not have.
    spaced_symbol: String,
    starts_with_letter: bool,
    ends_with_letter: bool,
}

impl CurrencyPatterns {
    pub fn try_new(locale: &Locale, currency: CurrencyType) -> Result<Self, DataError> {
        let locale = &with_euro_layout(locale, currency);
        let data_locale = CurrencyEssentialsV1::make_locale(locale.into());
        // Some locales have other patterns for the numbering system of a `-u-nu-` extension.
        let prefs = DecimalFormatterPreferences::from(locale);
        let with_numbering_system = prefs
            .nu_id(&data_locale)
            .map(|id| load(id).allow_identifier_not_found())
            .transpose()?
            .flatten();
        let patterns: DataPayload<CurrencyEssentialsV1> = match with_numbering_system {
            Some(res) => res,
            None => load(DataIdentifierBorrowed::for_locale(&data_locale))?,
        }
        .payload;

        let mut buffer = Default::default();
        let attributes =
            CurrencySymbolsV1::make_attributes(currency, CurrencySymbolsV1::SHORT, &mut buffer);
        let id = DataIdentifierBorrowed::for_marker_attributes_and_locale(attributes, &data_locale);
        let symbol = load::<CurrencySymbolsV1>(id).allow_identifier_not_found()?;
        let (symbol, starts_with_letter, ends_with_letter) = match &symbol {
            Some(res) => {
                let symbol = res.payload.get();
                let text = match symbol.as_str() {
                    // `CVE` in `pt-CV` uses the sign as the decimal separator. CLDR has this
                    // invisible symbol for it, and ICU4X removes it.
                    "" => "\u{200b}",
                    text => text,
                };
                // UTS 35 also puts a space between a period and a digit, as in `Cg. 1.00`.
                let ends_with_letter = symbol.ends_with_letter() || text.ends_with('.');
                (
                    text.to_string(),
                    symbol.starts_with_letter(),
                    ends_with_letter,
                )
            }
            None => (currency.iso_code().to_string(), true, true),
        };
        // UTS 35 `currencySpacing`: the pattern of `en-ZA` for letters has no space, so add it. All
        // patterns with the symbol after the number have one.
        let layout = patterns
            .get()
            .get_positive(starts_with_letter, ends_with_letter)
            .interpolate_to_string(("0", "¤"));
        let space = if ends_with_letter && layout.contains("¤0") {
            "\u{a0}"
        } else {
            ""
        };
        Ok(Self {
            patterns,
            spaced_symbol: format!("{symbol}{space}"),
            symbol,
            starts_with_letter,
            ends_with_letter,
        })
    }

    /// Join the symbol and `minus`, which is empty for a positive value, to `number`.
    pub fn apply(&self, minus: &str, number: &str, is_finite: bool) -> String {
        let patterns = self.patterns.get();
        // A space separates letters from digits only, so there is none in `CHFNaN`.
        let (symbol, starts, ends) = if is_finite {
            let symbol = &self.spaced_symbol;
            (symbol, self.starts_with_letter, self.ends_with_letter)
        } else {
            (&self.symbol, false, false)
        };
        let values = (number, symbol.as_str());
        // Some locales have a pattern for negative amounts that includes the sign: `CHF-1.00`.
        let with_sign = if minus.is_empty() {
            None
        } else {
            patterns.get_negative(starts, ends)
        };
        match with_sign {
            Some(pattern) => pattern.interpolate_to_string(values),
            None => {
                let pattern = patterns.get_positive(starts, ends);
                format!("{minus}{}", pattern.interpolate(values))
            }
        }
    }
}

/// The locale that has the layout of `EUR` amounts for `locale`.
///
/// CLDR has a pattern for only this currency in `en-150`: `€1.00`, but `1.00 £`. ICU joins it to the
/// separators of `en-150` in all child locales, for example `en-DE`. ICU4X does not have this
/// pattern, but it is the one of `en`. `en-AT` has a pattern of its own.
fn with_euro_layout(locale: &Locale, currency: CurrencyType) -> Locale {
    let mut result = locale.clone();
    if currency.iso_code() == "EUR"
        && locale.id.language == language!("en")
        && locale.id.region != Some(region!("AT"))
    {
        let europe = locale!("en-150").into();
        let mut parents = LocaleFallbacker::new()
            .for_config(Default::default())
            .fallback_for((&locale.id).into());
        while !parents.get().is_unknown() && *parents.get() != europe {
            parents.step();
        }
        if *parents.get() == europe {
            // Without a region ICU4X takes the one of a `-u-sd-` extension.
            result.id.region = Some(region!("US"));
        }
    }
    result
}

/// Load data that is in the binary, without a log message if it is not there.
pub(crate) fn load<M: DataMarker>(id: DataIdentifierBorrowed) -> Result<DataResponse<M>, DataError>
where
    Baked: DataProvider<M>,
{
    let mut request = DataRequest {
        id,
        ..Default::default()
    };
    request.metadata.silent = true;
    Baked.load(request)
}

/// A formatter with the separators of a currency, which can be different from those of a plain
/// number. For example, `CVE` in `pt-CV` has a dollar sign as the decimal separator.
pub(crate) fn decimal_formatter(
    locale: &Locale,
    currency: CurrencyType,
    options: DecimalFormatterOptions,
) -> Result<DecimalFormatter, DataError> {
    // In these locales all currencies have other separators than plain numbers, for example
    // `€ 1.234,50` and `1 234,5`. ICU4X does not have this data (unicode-org/icu4x#8300), but
    // another locale has the same separators for plain numbers.
    let mut locale = with_euro_layout(locale, currency);
    match (locale.id.language.as_str(), locale.id.region) {
        ("de", Some(region)) if region.as_str() == "AT" => locale.id.region = Some(region!("DE")),
        ("fr", Some(region)) if region.as_str() == "CH" => locale.id.language = language!("de"),
        _ => {}
    }
    DecimalFormatter::try_new_unstable(&CurrencyDecimals(currency), (&locale).into(), options)
}

struct CurrencyDecimals(CurrencyType);

impl DataProvider<DecimalSymbolsV1> for CurrencyDecimals {
    fn load(&self, req: DataRequest) -> Result<DataResponse<DecimalSymbolsV1>, DataError> {
        let numbering_system = DecimalSymbolsV1::parse_attributes(req.id.marker_attributes);
        let mut buffer = Default::default();
        let attributes =
            CurrencyDecimalSymbolsV1::make_attributes(numbering_system, self.0, &mut buffer);
        let id =
            DataIdentifierBorrowed::for_marker_attributes_and_locale(attributes, req.id.locale);
        match load::<CurrencyDecimalSymbolsV1>(id).allow_identifier_not_found()? {
            Some(res) => Ok(res.cast()),
            None => icu_decimal::provider::Baked.load(req),
        }
    }
}

impl DataProvider<DecimalDigitsV1> for CurrencyDecimals {
    fn load(&self, req: DataRequest) -> Result<DataResponse<DecimalDigitsV1>, DataError> {
        icu_decimal::provider::Baked.load(req)
    }
}

#[cfg(test)]
mod tests {
    use crate::{NumberFormatOptions, NumberFormatter, NumberStyle};

    fn format(locale: &str, currency: Option<&str>, value: f64) -> String {
        let options = NumberFormatOptions {
            style: match currency {
                Some(_) => NumberStyle::Currency,
                None => NumberStyle::Decimal,
            },
            currency: currency.map(Into::into),
            ..Default::default()
        };
        NumberFormatter::try_new(&[locale.into()], &"en-US", options)
            .unwrap()
            .format(value)
    }

    #[test]
    fn formats_amounts_like_node() {
        // The values come from Node 26, which has the same CLDR version.
        let amounts = [
            ("pl-PL", "PLN", 1234.5, "1234,50\u{a0}zł"),
            ("pl-PL", "PLN", 12345.6, "12\u{a0}345,60\u{a0}zł"),
            ("de-DE", "EUR", -1234.5, "-1.234,50\u{a0}€"),
            ("en-US", "EUR", 1234.5, "€1,234.50"),
            ("pt-BR", "BRL", 1234.5, "R$\u{a0}1.234,50"),
            ("en-IN", "INR", 1234567.5, "₹12,34,567.50"),
            ("ja-JP", "JPY", 1234.5, "\u{ffe5}1,235"),
            (
                "ar-EG",
                "EGP",
                -1234.5,
                "\u{61c}-\u{200f}١٬٢٣٤٫٥٠\u{a0}ج.م.\u{200f}",
            ),
            (
                "ar-EG-u-nu-latn",
                "EGP",
                -1234.5,
                "\u{200f}\u{200e}-1,234.50\u{a0}ج.م.\u{200f}",
            ),
            ("nl-NL", "EUR", -1234.5, "€\u{a0}-1.234,50"),
            ("de-CH", "CHF", 1234.5, "CHF\u{a0}1'234.50"),
            ("de-CH", "CHF", -1234.5, "CHF-1'234.50"),
            ("sv-SE", "SEK", -1234.5, "\u{2212}1\u{a0}234,50\u{a0}kr"),
            (
                "he-IL",
                "ILS",
                -1234.5,
                "\u{200f}\u{200e}-1,234.50\u{a0}\u{200f}₪",
            ),
            ("de-AT", "EUR", 1234567.5, "€\u{a0}1.234.567,50"),
            ("fr-CH", "CHF", 1234.5, "1'234.50\u{a0}CHF"),
            ("pt-CV", "CVE", 1234.5, "1234$50\u{a0}\u{200b}"),
            ("en-US", "CHF", 1234.5, "CHF\u{a0}1,234.50"),
            ("en-ZA", "CHF", 1234.5, "CHF\u{a0}1\u{a0}234,50"),
            ("en-ZA", "ZAR", -1234.5, "-R\u{a0}1\u{a0}234,50"),
            ("en-ZA", "EUR", 1234.5, "€1\u{a0}234,50"),
            ("en-ZA", "CHF", f64::INFINITY, "CHF∞"),
            ("en-150", "EUR", 1234.5, "€1,234.50"),
            ("en-150", "GBP", 1234.5, "1,234.50\u{a0}£"),
            ("en-DE", "EUR", -1234.5, "-€1,234.50"),
            ("en-DE", "GBP", 1234.5, "1.234,50\u{a0}£"),
            ("en-AT", "EUR", 1234.5, "€\u{a0}1.234,50"),
            ("en-DE-u-sd-deby", "EUR", 1234.5, "€1,234.50"),
            ("de-AT-u-sd-at9", "EUR", 1234.5, "€\u{a0}1.234,50"),
            ("en-US", "CHF", f64::NAN, "CHFNaN"),
            ("en-US", "CHF", f64::NEG_INFINITY, "-CHF∞"),
            ("en-US", "XCG", 1234.5, "Cg.\u{a0}1,234.50"),
            ("en-US", "KWD", 1.0, "KWD\u{a0}1.000"),
            ("en-US", "abc", 1.0, "ABC\u{a0}1.00"),
        ];
        for (locale, currency, value, expected) in amounts {
            let text = format(locale, Some(currency), value);
            assert_eq!(text, expected, "{locale} {currency} {value}");
        }
    }

    #[test]
    fn the_minus_sign_is_that_of_the_locale() {
        assert_eq!(format("en-US", None, -5.5), "-5.5");
        assert_eq!(format("sv-SE", None, -5.5), "\u{2212}5,5");
        assert_eq!(
            format("he-IL", None, f64::NEG_INFINITY),
            "\u{200e}-\u{221e}"
        );
    }

    /// CLDR has the ISO code as the symbol here (`1,00 USD`). ICU4X 0.7 leaves out such symbols,
    /// so the one of the root locale appears. unicode-org/icu4x#8652 corrects it with an empty
    /// symbol and `is_iso_code()`. If this test fails after an update, use that function in
    /// [`super::CurrencyPatterns::try_new`]: the amount has no visible currency without it.
    #[test]
    fn symbols_equal_to_the_iso_code_are_not_in_the_data() {
        assert_eq!(format("pl-PL", Some("USD"), 1.0), "1,00\u{a0}US$");
    }
}
