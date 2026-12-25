use stacktite_core::Currency;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Title {
    PostedDate,
    Date,
    OtherDate,
    Payee,
    Description,
    Details,
    Memo,
    Reference,
    Type,
    Amount,
    MoneyIn,
    MoneyOut,
    Balance,
    Status,
    TransactionId,
}

const TITLES: &[(Title, &[&str])] = &[
    (
        Title::PostedDate,
        &[
            "posted date",
            "post date",
            "posting date",
            "date posted",
            "posted",
            "booking date",
            "completed date",
            "buchungstag",
            "buchungsdatum",
            "boekdatum",
            "fecha contable",
            "data contabile",
            "date de comptabilisation",
        ],
    ),
    (Title::Date, &["date", "datum", "fecha", "data"]),
    (
        Title::OtherDate,
        &[
            "transaction date",
            "trans date",
            "date of transaction",
            "started date",
            "value date",
            "valuta",
            "valutadatum",
            "wertstellung",
            "date valeur",
            "date de valeur",
            "date operation",
            "date opération",
            "fecha valor",
            "fecha operación",
            "data valuta",
            "data operazione",
            "rentedatum",
        ],
    ),
    (
        Title::Payee,
        &[
            "payee",
            "merchant",
            "merchant name",
            "name",
            "counterparty",
            "counter party",
            "counterparty name",
            "beneficiary",
            "empfänger",
            "zahlungsempfänger",
            "auftraggeber empfänger",
            "begünstigter zahlungspflichtiger",
            "bénéficiaire",
            "beneficiario",
            "naam tegenpartij",
            "naam omschrijving",
        ],
    ),
    (
        Title::Description,
        &[
            "description",
            "transaction description",
            "narrative",
            "libellé",
            "libelle",
            "concepto",
            "descripción",
            "descrizione",
            "omschrijving",
        ],
    ),
    (
        Title::Details,
        &["details", "transaction details", "particulars"],
    ),
    (
        Title::Memo,
        &[
            "memo",
            "note",
            "notes",
            "notes and tags",
            "extended details",
            "verwendungszweck",
            "mededelingen",
        ],
    ),
    (
        Title::Reference,
        &[
            "reference",
            "ref",
            "reference number",
            "transaction reference",
            "referenz",
            "référence",
            "referencia",
        ],
    ),
    (
        Title::Type,
        &[
            "type",
            "transaction type",
            "buchungstext",
            "umsatzart",
            "mutatiesoort",
        ],
    ),
    (
        Title::Amount,
        &[
            "amount",
            "transaction amount",
            "value",
            "betrag",
            "umsatz",
            "montant",
            "importe",
            "importo",
            "bedrag",
        ],
    ),
    (
        Title::MoneyIn,
        &[
            "in",
            "money in",
            "paid in",
            "credit",
            "credits",
            "credit amount",
            "deposit",
            "deposits",
            "haben",
            "crédit",
            "haber",
            "abono",
            "entrate",
            "avere",
        ],
    ),
    (
        Title::MoneyOut,
        &[
            "out",
            "money out",
            "paid out",
            "debit",
            "debits",
            "debit amount",
            "withdrawal",
            "withdrawals",
            "soll",
            "débit",
            "debe",
            "cargo",
            "uscite",
            "dare",
        ],
    ),
    (
        Title::Balance,
        &[
            "balance",
            "running balance",
            "account balance",
            "available balance",
            "balance after transaction",
            "saldo",
            "saldo nach buchung",
            "kontostand",
            "solde",
        ],
    ),
    (
        Title::Status,
        &[
            "status",
            "state",
            "transaction status",
            "buchungsstatus",
            "statut",
            "estado",
            "stato",
        ],
    ),
    (
        Title::TransactionId,
        &[
            "id",
            "transaction id",
            "transactionid",
            "txn id",
            "unique id",
            "unique transaction id",
            "transaction number",
            "fitid",
        ],
    ),
];

const PENDING: &[&str] = &[
    "pending",
    "authorised",
    "authorized",
    "vorgemerkt",
    "en attente",
    "pendiente",
];

pub(super) fn read_title(text: &str, currency: Currency) -> Option<Title> {
    let words = title_words(text, currency);
    TITLES
        .iter()
        .find(|(_, names)| names.contains(&words.as_str()))
        .map(|(title, _)| *title)
}

pub(super) fn means_pending(text: &str) -> bool {
    PENDING.contains(&text.trim().to_lowercase().as_str())
}

fn title_words(text: &str, currency: Currency) -> String {
    let outside_brackets = text.split('(').next().unwrap_or_default().to_lowercase();
    let code = currency.code().to_lowercase();
    outside_brackets
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty() && *word != code)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn title(text: &str) -> Option<Title> {
        read_title(text, Currency::new("GBP").unwrap())
    }

    #[test]
    fn reads_a_title_whatever_its_case_punctuation_or_currency() {
        for text in [
            "Money out",
            " MONEY OUT ",
            "Money Out (£)",
            "Money_Out",
            "Money Out GBP",
        ] {
            assert_eq!(title(text), Some(Title::MoneyOut), "{text:?}");
        }
        assert_eq!(title("Empfänger"), Some(Title::Payee));
        assert_eq!(title("Auftraggeber / Empfänger"), Some(Title::Payee));
    }

    #[test]
    fn does_not_read_a_title_inside_a_longer_one() {
        for text in ["", "Local amount", "Account name", "Sort code", "4.50"] {
            assert_eq!(title(text), None, "{text:?}");
        }
    }

    #[test]
    fn every_title_has_one_meaning_and_can_be_matched() {
        let mut seen = HashSet::new();
        for (meaning, names) in TITLES {
            for name in *names {
                assert!(seen.insert(*name), "{name:?} is listed twice");
                assert_eq!(title(name), Some(*meaning), "{name:?}");
            }
        }
    }
}
