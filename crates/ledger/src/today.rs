use rusqlite::Connection;
use stacktite_core::Date;

use crate::Result;

pub fn today() -> Result<Date> {
    local_date("now")
}

fn local_date(moment: &str) -> Result<Date> {
    let conn = Connection::open_in_memory()?;
    Ok(
        conn.query_row("SELECT date(?1, 'localtime')", [moment], |row| {
            let date: String = row.get(0)?;
            Date::from_iso(&date).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
            })
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_date_is_the_one_on_the_clock_where_the_user_is() {
        const NAME: &str = "today::tests::the_date_is_the_one_on_the_clock_where_the_user_is";
        const ZONE: &str = "STACKTITE_TEST_ZONE";
        const BRITAIN: &str = "GMT0BST,M3.5.0/1,M10.5.0";
        const NEW_YORK: &str = "EST5EDT,M3.2.0,M11.1.0";

        let expected = match std::env::var(ZONE).as_deref() {
            Ok(BRITAIN) => [
                ("2026-06-30 22:59:59", "2026-06-30"),
                ("2026-06-30 23:00:00", "2026-07-01"),
                ("2026-12-31 23:59:59", "2026-12-31"),
                ("2027-01-01 00:00:00", "2027-01-01"),
            ],
            Ok(NEW_YORK) => [
                ("2026-07-01 03:59:59", "2026-06-30"),
                ("2026-07-01 04:00:00", "2026-07-01"),
                ("2027-01-01 04:59:59", "2026-12-31"),
                ("2027-01-01 05:00:00", "2027-01-01"),
            ],
            _ => {
                for zone in [BRITAIN, NEW_YORK] {
                    let run = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", NAME])
                        .env("TZ", zone)
                        .env(ZONE, zone)
                        .output()
                        .unwrap();
                    let said = String::from_utf8_lossy(&run.stdout);
                    assert!(run.status.success(), "{zone}: {said}");
                    assert!(said.contains("1 passed"), "{zone}: {said}");
                }
                return;
            }
        };
        for (moment, date) in expected {
            assert_eq!(local_date(moment).unwrap().to_string(), date, "{moment}");
        }
    }

    #[test]
    fn a_clock_that_gives_no_date_is_an_error() {
        assert!(today().is_ok());
        assert!(local_date("not a moment").is_err());
    }
}
