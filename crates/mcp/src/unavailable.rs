use rmcp::model::{ContentBlock, IntoContents};
use stacktite_ledger::{Error as LedgerError, OpenFailure};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unavailable {
    #[error(
        "Stacktite can't find the user's home folder, which is where it keeps their data. Ask \
         them to check that their user account has one, then to restart this MCP server."
    )]
    NoHomeFolder,
    #[error("{}, then to restart this MCP server.", problem(*.0))]
    Unopened(OpenFailure),
    #[error("{}, {}.", problem(*.0), if needs_restart(*.0) {
        "then to restart this MCP server"
    } else {
        "then try again"
    })]
    Unread(OpenFailure),
    #[error(
        "Something went wrong inside Stacktite, so it can't answer. The user's data is safe. If \
         trying again doesn't help, tell the user."
    )]
    Panicked,
}

impl Unavailable {
    pub fn unopened(error: &LedgerError) -> Self {
        Unavailable::Unopened(error.open_failure())
    }

    pub(crate) fn unread(error: &LedgerError) -> Self {
        Unavailable::Unread(error.open_failure())
    }
}

impl IntoContents for Unavailable {
    fn into_contents(self) -> Vec<ContentBlock> {
        self.to_string().into_contents()
    }
}

fn needs_restart(failure: OpenFailure) -> bool {
    matches!(failure, OpenFailure::NewerSchema | OpenFailure::Unreadable)
}

fn problem(failure: OpenFailure) -> &'static str {
    match failure {
        OpenFailure::NewerSchema => {
            "A newer version of Stacktite has upgraded the user's data, and this one can't read \
             it. The data is safe. Ask the user to check that Stacktite is up to date"
        }
        OpenFailure::NoDirectory => {
            "Stacktite can't create the folder it keeps the user's data in. It may not be allowed \
             to write there, or something else may be in the way. Ask the user to check that place"
        }
        OpenFailure::NoAccess => {
            "Stacktite can't open the file that holds the user's data. It may not be allowed to \
             use the file or its folder. Ask the user to check their permissions"
        }
        OpenFailure::InUse => {
            "Another program is keeping the user's Stacktite data locked. Nothing saved was lost. \
             Ask the user to close that program or let it finish"
        }
        OpenFailure::DiskFull => {
            "The user's disk is full, and Stacktite needs some free space to open their data. \
             Nothing saved was lost. Ask the user to make room on the disk"
        }
        OpenFailure::Unreadable => {
            "The file that holds the user's data is damaged, or it isn't a Stacktite file. Ask \
             the user to keep it, as their data may still be in it, and to go back to a copy if they \
             have one, as Stacktite's README explains"
        }
        OpenFailure::UnusableDisk => {
            "Stacktite can't use the disk the user's data is on. The disk may be failing or \
             disconnected, or it may be a network drive, which Stacktite can't use. Ask the user \
             to check the disk"
        }
        OpenFailure::Unexpected => {
            "Something unexpected went wrong with the user's Stacktite data. Ask the user to keep \
             the file, as their data may still be in it, and to look for the error in this MCP \
             server's log"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [OpenFailure; 8] = [
        OpenFailure::NewerSchema,
        OpenFailure::NoDirectory,
        OpenFailure::NoAccess,
        OpenFailure::InUse,
        OpenFailure::DiskFull,
        OpenFailure::Unreadable,
        OpenFailure::UnusableDisk,
        OpenFailure::Unexpected,
    ];

    #[test]
    fn a_ledger_that_never_opened_always_needs_the_server_restarted() {
        for unavailable in ALL
            .map(Unavailable::Unopened)
            .into_iter()
            .chain([Unavailable::NoHomeFolder])
        {
            let said = unavailable.to_string();
            assert!(
                said.ends_with(", then to restart this MCP server."),
                "{said}"
            );
        }
    }

    #[test]
    fn a_failed_read_needs_a_restart_only_when_trying_again_cannot_help() {
        for failure in ALL {
            let said = Unavailable::Unread(failure).to_string();
            let restart = said.ends_with(", then to restart this MCP server.");
            let again = said.ends_with(", then try again.");
            assert!(restart != again, "{said}");
            assert_eq!(restart, needs_restart(failure), "{said}");
        }
    }

    #[test]
    fn no_failure_asks_for_the_file_to_be_deleted_or_shows_a_technical_word() {
        for unavailable in ALL
            .into_iter()
            .flat_map(|failure| [Unavailable::Unopened(failure), Unavailable::Unread(failure)])
            .chain([Unavailable::NoHomeFolder, Unavailable::Panicked])
        {
            let said = unavailable.to_string().to_lowercase();
            for word in ["sqlite", "schema", " wal", "delete", "remove", "panic"] {
                assert!(!said.contains(word), "{said}");
            }
        }
    }
}
