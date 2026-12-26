//! User-initiated compatibility commands only. No feed, network client, timer or installer.

pub const STORE_ONLY: &str = "This edition receives updates only through Aha Store.";

pub(crate) fn check(app: &mut crate::WordApp) {
    app.status(STORE_ONLY);
}
