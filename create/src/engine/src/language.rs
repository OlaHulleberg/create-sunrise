//! What a client's language makes of Create's texts and numbers.

use crate::tank::Fluid;

/// The language a client shows its texts in.
pub trait Language {
    /// `CreateLang.translate`: the text of `create.<key>`.
    fn text(&self, key: &str) -> String;

    /// `CreateLang.number`.
    fn number(&self, v: f64) -> String;

    /// `CreateLang.fluidName`.
    fn fluid(&self, fluid: Fluid) -> String;

    /// [`Language::text`] with its arguments put in.
    fn with(&self, key: &str, args: &[&str]) -> String {
        fill(self.text(key), args)
    }
}

/// `text` with `args` in place of its `%1$s`, `%2$s`, ...
pub fn fill(mut text: String, args: &[&str]) -> String {
    for (i, a) in args.iter().enumerate() {
        text = text.replace(&format!("%{}$s", i + 1), a);
    }
    text
}

/// How a language writes numbers: Catnip's `LangNumberFormat`, Java's `NumberFormat` of the
/// game's language with grouping and at most two decimals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberFormat {
    group: char,
    group_size: usize,
    point: char,
    minus: &'static str,
    zero: char,
}

const ENGLISH: NumberFormat = NumberFormat {
    group: ',',
    group_size: 3,
    point: '.',
    minus: "-",
    zero: '0',
};
/// `LangNumberFormat.format` puts a plain space for a no-break one, but not for a narrow one.
const SPACED: NumberFormat = NumberFormat {
    group: ' ',
    point: ',',
    ..ENGLISH
};
const DOTTED: NumberFormat = NumberFormat {
    group: '.',
    point: ',',
    ..ENGLISH
};
const LONG_MINUS: &str = "\u{2212}";

impl NumberFormat {
    /// Of a game language, by its code (`de_de`). One Java has no format for is written as in
    /// English.
    pub fn of(language: &str) -> NumberFormat {
        match language {
            "ast_es" | "az_az" | "bs_ba" | "ca_es" | "da_dk" | "de_de" | "el_gr" | "es_ar"
            | "es_cl" | "es_ec" | "es_es" | "es_uy" | "es_ve" | "fur_it" | "fy_nl" | "gl_es"
            | "id_id" | "is_is" | "it_it" | "jv_id" | "lb_lu" | "lo_la" | "mk_mk" | "nds_de"
            | "nl_be" | "nl_nl" | "pt_br" | "ro_ro" | "sr_cs" | "sr_sp" | "tr_tr" | "vi_vn" => {
                DOTTED
            }
            "af_za" | "be_by" | "be_latn" | "bg_bg" | "br_fr" | "cs_cz" | "cv_cu" | "de_at"
            | "en_pt" | "eo_uy" | "fr_ca" | "hu_hu" | "hy_am" | "ka_ge" | "kk_kz" | "ky_kg"
            | "lv_lv" | "oc_fr" | "pl_pl" | "pt_pt" | "ru_ru" | "sah_sah" | "sk_sk" | "sq_al"
            | "szl" | "tt_ru" | "uk_ua" | "uz_uz" => SPACED,
            "et_ee" | "fi_fi" | "ksh" | "lt_lt" | "nn_no" | "no_no" | "se_no" | "sv_se" => {
                NumberFormat {
                    minus: LONG_MINUS,
                    ..SPACED
                }
            }
            "eu_es" | "fo_fo" | "hr_hr" | "sl_si" => NumberFormat {
                minus: LONG_MINUS,
                ..DOTTED
            },
            "fr_ch" | "fr_fr" | "vec_it" => NumberFormat {
                group: '\u{202f}',
                ..SPACED
            },
            "de_ch" => NumberFormat {
                group: '\u{2019}',
                ..ENGLISH
            },
            "lmo" => NumberFormat {
                group: '\u{2019}',
                ..SPACED
            },
            "tok" => NumberFormat {
                group_size: 2,
                ..SPACED
            },
            "he_il" => NumberFormat {
                minus: "\u{200e}-",
                ..ENGLISH
            },
            "ar_sa" => NumberFormat {
                group: '\u{66c}',
                point: '\u{66b}',
                minus: "\u{61c}-",
                zero: '\u{660}',
                ..ENGLISH
            },
            "fa_ir" => NumberFormat {
                group: '\u{66c}',
                point: '\u{66b}',
                minus: "\u{200e}\u{2212}",
                zero: '\u{6f0}',
                ..ENGLISH
            },
            _ => ENGLISH,
        }
    }

    pub fn format(self, v: f64) -> String {
        // `Mth.equal(d, 0)`.
        let v = if v.abs() < 1.0e-5 { 0.0 } else { v };
        let text = format!("{:.2}", v.abs());
        let text = text.trim_end_matches('0').trim_end_matches('.');
        let (int, frac) = text.split_once('.').unwrap_or((text, ""));
        let digit = |c: char| {
            c.to_digit(10)
                .and_then(|d| char::from_u32(self.zero as u32 + d))
                .unwrap_or(c)
        };
        let mut out = String::new();
        if v < 0.0 {
            out.push_str(self.minus);
        }
        for (i, c) in int.chars().enumerate() {
            if i > 0 && (int.len() - i) % self.group_size == 0 {
                out.push(self.group);
            }
            out.push(digit(c));
        }
        if !frac.is_empty() {
            out.push(self.point);
            out.extend(frac.chars().map(digit));
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Shows each key as itself with its arguments, numbers as in German and a fluid by its id.
    pub(crate) struct Keys;

    impl Language for Keys {
        fn text(&self, key: &str) -> String {
            format!("<{key}>")
        }

        fn number(&self, v: f64) -> String {
            NumberFormat::of("de_de").format(v)
        }

        fn fluid(&self, fluid: Fluid) -> String {
            fluid.id().to_owned()
        }

        fn with(&self, key: &str, args: &[&str]) -> String {
            format!("<{key}:{}>", args.join("|"))
        }
    }

    #[test]
    fn numbers_are_written_as_java_writes_them_in_the_game_s_language() {
        let of = |l: &str| [1234567.5, -1000.0, 0.126].map(|v| NumberFormat::of(l).format(v));
        assert_eq!(of("en_us"), ["1,234,567.5", "-1,000", "0.13"]);
        assert_eq!(of("nobody"), of("en_us"));
        assert_eq!(of("de_de"), ["1.234.567,5", "-1.000", "0,13"]);
        assert_eq!(of("pl_pl"), ["1 234 567,5", "-1 000", "0,13"]);
        assert_eq!(
            of("fr_fr"),
            ["1\u{202f}234\u{202f}567,5", "-1\u{202f}000", "0,13"]
        );
        assert_eq!(of("sv_se")[1], "\u{2212}1 000");
        assert_eq!(of("de_ch")[0], "1\u{2019}234\u{2019}567.5");
        assert_eq!(of("tok")[0], "1 23 45 67,5");
        assert_eq!(of("he_il")[1], "\u{200e}-1,000");
        assert_eq!(of("ar_sa")[1], "\u{61c}-١٬٠٠٠");
        assert_eq!(of("fa_ir")[2], "۰٫۱۳");
        assert_eq!(NumberFormat::of("en_us").format(-0.000001), "0");
    }
}
