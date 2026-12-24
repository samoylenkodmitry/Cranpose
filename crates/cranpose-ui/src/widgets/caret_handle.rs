/// What a text field shows under the caret that a pointer has put there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CaretHandle {
    /// A round handle moves the caret, as on Android. A tap on it opens the
    /// menu of the caret.
    #[default]
    Shown,
    /// No handle, as on iOS. A tap of a finger that leaves the caret in its
    /// place opens the menu of the caret or closes it.
    Hidden,
}
