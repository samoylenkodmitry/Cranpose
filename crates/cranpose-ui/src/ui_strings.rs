/// Framework-owned strings. Applications override them in the `cranpose-ui` namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiString {
    /// Copies selected text.
    Copy,
    /// Cuts selected text.
    Cut,
    /// Pastes the clipboard.
    Paste,
    /// Selects all text.
    SelectAll,
    /// Reverts an edit.
    Undo,
    /// Reapplies an edit.
    Redo,
    /// Default search-field hint and search-button accessibility label.
    Search,
    /// Shows the month before in a date picker.
    PreviousMonth,
    /// Shows the month after in a date picker.
    NextMonth,
    /// Names the month wheel of a date picker.
    Month,
    /// Names the year wheel of a date picker.
    Year,
    /// Names the hour wheel of a time picker.
    Hour,
    /// Names the minute wheel of a time picker.
    Minute,
    /// Raises a stepper's value by one step.
    Increment,
    /// Lowers a stepper's value by one step.
    Decrement,
    /// Closes a sheet or a panel.
    Close,
    /// Deletes an item.
    Delete,
    /// Titles a color picker.
    Color,
    /// The page of a color picker with a grid of colors.
    ColorGrid,
    /// The page of a color picker with every hue and shade.
    ColorSpectrum,
    /// The page of a color picker with a slider for each channel.
    ColorSliders,
    /// The red channel of a color.
    Red,
    /// The green channel of a color.
    Green,
    /// The blue channel of a color.
    Blue,
    /// The opacity of a color.
    Opacity,
    /// The field for a color's sRGB hex code.
    HexColor,
    /// Adds the picked color to the swatches of a color picker.
    AddSwatch,
    /// Opens the system's menu from a text menu.
    SystemMenu,
}

impl UiString {
    /// Resolves this label during composition. Without localization, returns English.
    #[track_caller]
    pub fn resolve(self) -> String {
        #[cfg(feature = "localization")]
        {
            crate::localization::localized(&MESSAGES[self as usize], []).into()
        }
        #[cfg(not(feature = "localization"))]
        {
            [
                "Copy",
                "Cut",
                "Paste",
                "Select all",
                "Undo",
                "Redo",
                "Search",
                "Previous month",
                "Next month",
                "Month",
                "Year",
                "Hour",
                "Minute",
                "Increment",
                "Decrement",
                "Close",
                "Delete",
                "Color",
                "Grid",
                "Spectrum",
                "Sliders",
                "Red",
                "Green",
                "Blue",
                "Opacity",
                "sRGB Hex Color #",
                "Add color to swatches",
                "System menu",
            ][self as usize]
                .to_owned()
        }
    }
}

#[cfg(feature = "localization")]
static SOURCE: crate::localization::SourceCatalog =
    crate::localization::SourceCatalog::new("en", include_str!("../locales/en/cranpose-ui.ftl"));

#[cfg(feature = "localization")]
static MESSAGES: [crate::localization::Message; 28] = {
    use crate::localization::Message;
    [
        Message::new("cranpose-ui", "copy", &SOURCE),
        Message::new("cranpose-ui", "cut", &SOURCE),
        Message::new("cranpose-ui", "paste", &SOURCE),
        Message::new("cranpose-ui", "select-all", &SOURCE),
        Message::new("cranpose-ui", "undo", &SOURCE),
        Message::new("cranpose-ui", "redo", &SOURCE),
        Message::new("cranpose-ui", "search", &SOURCE),
        Message::new("cranpose-ui", "previous-month", &SOURCE),
        Message::new("cranpose-ui", "next-month", &SOURCE),
        Message::new("cranpose-ui", "month", &SOURCE),
        Message::new("cranpose-ui", "year", &SOURCE),
        Message::new("cranpose-ui", "hour", &SOURCE),
        Message::new("cranpose-ui", "minute", &SOURCE),
        Message::new("cranpose-ui", "increment", &SOURCE),
        Message::new("cranpose-ui", "decrement", &SOURCE),
        Message::new("cranpose-ui", "close", &SOURCE),
        Message::new("cranpose-ui", "delete", &SOURCE),
        Message::new("cranpose-ui", "color", &SOURCE),
        Message::new("cranpose-ui", "color-grid", &SOURCE),
        Message::new("cranpose-ui", "color-spectrum", &SOURCE),
        Message::new("cranpose-ui", "color-sliders", &SOURCE),
        Message::new("cranpose-ui", "red", &SOURCE),
        Message::new("cranpose-ui", "green", &SOURCE),
        Message::new("cranpose-ui", "blue", &SOURCE),
        Message::new("cranpose-ui", "opacity", &SOURCE),
        Message::new("cranpose-ui", "hex-color", &SOURCE),
        Message::new("cranpose-ui", "add-swatch", &SOURCE),
        Message::new("cranpose-ui", "system-menu", &SOURCE),
    ]
};

#[cfg(feature = "localization")]
/// Translations for Cranpose controls, with namespaces applications can override.
pub fn catalog() -> crate::localization::Catalog {
    crate::translations!("locales", fallback = "en")
}
