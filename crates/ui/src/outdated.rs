// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aKT3

use crate::empty_state::EmptyState;
use crate::icon::Icon;

const TITLE: &str = "Stacktite was updated and needs restarting";
const BODY: &str = "Quit and open it again to carry on. Everything you saved is safe. Anything \
                    you hadn\u{2019}t finished, such as an import, was not saved.";

pub(crate) fn message() -> EmptyState {
    EmptyState::new(Icon::Restart, TITLE, BODY)
}
