//! Валюты, о курсе которых можно спросить.

pub struct Currency {
    /// Код ЦБ для обычных денег, название монеты в CoinGecko — для криптовалют.
    pub code: &'static str,
    pub title: &'static str,
    pub words: &'static [&'static str],
    pub crypto: bool,
}

const fn fiat(code: &'static str, title: &'static str, words: &'static [&'static str]) -> Currency {
    Currency { code, title, words, crypto: false }
}

const fn coin(code: &'static str, title: &'static str, words: &'static [&'static str]) -> Currency {
    Currency { code, title, words, crypto: true }
}

pub const CURRENCIES: &[Currency] = &[
    fiat("USD", "доллар", &["доллар", "доллара", "бакс", "бакса"]),
    fiat("EUR", "евро", &["евро"]),
    fiat("CNY", "юань", &["юань", "юаня"]),
    fiat("GBP", "фунт", &["фунт", "фунта"]),
    fiat("KZT", "тенге", &["тенге"]),
    fiat("BYN", "белорусский рубль", &["белорусского рубля", "белорусский рубль"]),
    fiat("TRY", "лира", &["лира", "лиры"]),
    fiat("UAH", "гривна", &["гривна", "гривны"]),
    fiat("JPY", "иена", &["иена", "иены", "йены"]),
    coin("bitcoin", "биткоин", &["биткоин", "биткоина", "биток", "битка", "btc", "биткойна", "биткойн"]),
    coin("ethereum", "эфир", &["эфир", "эфира", "эфириум", "эфириума", "eth"]),
    coin("tether", "USDT", &["usdt", "тезер", "тезера", "юсдт", "юэсдэтэ"]),
    coin("the-open-network", "тон", &["тон", "тона", "тонкоин", "тонкоина", "ton"]),
    coin("solana", "солана", &["солана", "соланы", "сол", "sol"]),
    coin("dogecoin", "доги", &["доги", "догикоин", "догикоина"]),
];

pub fn currency(name: &str) -> Option<&'static Currency> {
    let word = name.trim().to_lowercase();
    CURRENCIES.iter().find(|c| c.words.contains(&word.as_str()) || c.code.to_lowercase() == word)
}
