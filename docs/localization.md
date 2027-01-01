# Localization

Enable `cranpose`'s `localization` feature (or `cranpose-ui/localization` when
using the UI crate directly). Ordinary string literals keep their existing
meaning. Mark only text that should be translated:

```rust
Text(tr!("Save"), Modifier::empty(), TextStyle::default());
Text(tr!("Hello, {name}!", name = user.name.as_str()), modifier, style);
LiquidMenuItem::new(tr!("Open", context = "file action"));
Modifier::empty().content_description(tr!("Close dialog"));
```

`tr!` runs during composition, and the compiler checks that. `#[composable]`
puts the value `tr_runs_only_in_composables` at the top of each composable
body, and `tr!` reads it. A `tr!` in a plain function, such as a helper that a
task callback calls, fails to build with "cannot find value
`tr_runs_only_in_composables`". Such a helper either becomes `#[composable]`
or returns a `message!`. A closure written inside a composable sees the value,
so the check cannot tell a content closure from a click handler there: a
`tr!` in a handler or a task callback still compiles and panics at run time
with "no active composer". Use `message!` in those closures. The check reads
the value with `let _`, so a closure that uses `tr!` captures nothing for it
and stays `'static`.

The `LocalizedText` result of `tr!` shares immutable
annotated text with `Text` and converts to `String` for APIs that own strings.
Borrowed argument strings need live only through the call. Numeric arguments
stay numeric, so translators can choose plural forms. Do not translate pieces
of a sentence separately or preformat a numeric count into a string.

## Catalogs and language selection

Store Fluent files at `locales/<language>/<package-name>.ftl`. The namespace of
an inline `tr!` is the owning Cargo package's name, including hyphens. Embed the
catalogs once and provide a language at the app root:

```rust
let translations = translations!("locales", fallback = "en");
let language = rememberMutableStateOf(|| Locale::parse("en").expect("known locale"));
ProvideLocalization(&translations, language.value(), || App());
```

Changing `language` updates subscribed components, including accessibility
descriptions. Providers can be nested; separate windows and tests can use
different languages. `ProvideLocalization` supplies a layout-direction default.
Use `ProvideLayoutDirection` inside it for a region that must keep its direction.

`translations!` checks embedded Fluent syntax, references, duplicate definitions,
and argument contracts against source-language catalogs during compilation. It
permits missing translations because runtime fallback is supported. Existing
files use `include_str!`, so their edits trigger rebuilds. To also track added or
removed catalog files, add this line to your app's `build.rs`:

```rust
fn main() {
    println!("cargo::rerun-if-changed=locales");
}
```

An optional `locales/localization.toml` declares the ordered languages offered
by an application. Each `[[locale]]` entry has a canonical `tag` matching a
catalog directory and a `native_name` for the language picker. When present,
`translations!` embeds this metadata in the returned `Catalog` and checks that
its tags match the catalog directories.

For a persistent in-app choice, share a `Localization` handle between the UI
and application services. The app supplies a `LanguagePreferenceStore` adapter
for its existing settings database:

```rust
let application = Localization::persistent(
    translations!("locales", fallback = "en"),
    cranpose::system_languages(),
    MySettingsStore,
);
ProvideApplicationLocalization(application, || App());
```

Inside the settings screen, pass `local_localization().current()`'s controller
to `cranpose::liquid::LiquidLanguagePicker`. The controller loads and saves
preferences asynchronously, retains only the latest pending choice, and
reports storage errors. The picker gets its languages from the catalog
manifest. `Localization::new` provides the same behavior without persistence.

Store `UiText` in application state for either literal text or a deferred
`message!`. Pass it directly to `Text` so retained notices follow language
changes. Outside composition, `application.text(&message!("Saved"))` uses the
same selected language and a bounded thread-local formatter cache.

Enable `localization-formatting` for `local_formatters()`, which shares ICU
date, decimal, percent, and currency formatters for the active language.
Formatting preserves a requested region even when messages use a broader
language catalog. Percent input is a ratio; currency formatting changes the
presentation, never the amount or currency.

The formatters link ICU4X's data of every locale. An app that names its
languages links less: ICU4X's `icu4x-datagen` writes the data of the locales
the app lists, and a build with `ICU4X_DATA_DIR` set takes that data in place
of its own.

```console
cargo install icu4x-datagen
icu4x-datagen --markers all --locales en de ja --format baked --out icu_data
ICU4X_DATA_DIR=$PWD/icu_data cargo build --release
```

Text layout reads its line break and character tables from the same directory,
so keep `--markers all`. [ICU4X's guide](https://github.com/unicode-org/icu4x/blob/main/tutorials/data-management.md)
describes the tool.

Enable `localized-arabic`, `localized-devanagari`, or `localized-cjk` only for
the fonts the application needs. Register the corresponding `ARABIC_FONT_PACK`,
`DEVANAGARI_FONT_PACK`, or `CJK_FONT_PACK` with `AppLauncher::with_font_pack`.
These optional assets retain the source character maps and include their
licenses in `cranpose-fonts`.

Chinese and Japanese lines wrap between characters, but a line never starts
with closing punctuation or a small kana and never ends with opening
punctuation. Korean wraps between syllables. With `LineBreak::HEADING`, or any
line break whose `word_break` is `WordBreak::Phrase`, Korean wraps at its
spaces. Japanese then wraps between phrases when the app enables
`japanese-phrase-line-breaks`. Thai, Lao, Khmer and Burmese put no
space between words. Enable `southeast-asian-line-breaks` so their lines wrap
between words, which ICU's dictionaries find; without it they wrap where the
line runs out. In every script a line keeps a combining mark with the letter
it sits on.

Chinese, Japanese and Korean draw one Han character in different forms. Text
in one of these languages takes Han characters from the first font that draws
the forms of its language: a font that names the language as a design language
in its `meta` table, whose family name ends in the region, as in Noto Sans JP,
or that declares the language's code page and no other Han one. Text that asks
for a font family draws in that family while it has the characters. The
language of a text is the one of its `ProvideLocalization`, or the first of
its style's `LocaleList`.

Enable `text-hyphenation` to hyphenate text that asks for `Hyphens.Auto`, and
name the languages the app supports in its root composable:

```rust
use cranpose_ui::text::{hyphenation_dictionaries, set_hyphenation_dictionaries};

set_hyphenation_dictionaries(&[
    hyphenation_dictionaries::ENGLISH_US,
    hyphenation_dictionaries::GERMAN_1996,
]);
```

The app holds the patterns of the languages it names and of no others. Text in
another language does not hyphenate.

An app can also download a font instead of embedding it, for example only
for the users who pick a language that needs it. Enable `installed-fonts`
and install the file once it is on disk, at startup or while the app runs:

```rust
cranpose::install_font_file(
    &FontFamily::named("Noto Sans Thai"),
    &fonts_dir.join("NotoSansThai-VF.ttf"),
    &[FontWeight::NORMAL, FontWeight::BOLD],
)?;
```

Text laid out from the next frame on uses the faces for the characters the
app's other fonts lack, and a style that names the family selects them. A
variable font is instanced at each listed weight. The file is opened once
and kept for the life of the process. `cranpose::install_font_bytes` installs a
font the app embeds, such as a small script font it always ships.

Language identifiers preserve script and region (`sr-Latn`, `sr-Cyrl`, `fr-CA`).
To use several ordered language preferences supplied by your platform host:

```rust
let translator = translations.negotiate(&preferred_locales);
ProvideTranslator(translator, || App());
```

To follow the operating system automatically, read `local_system_languages()`
inside composition and negotiate a translator from its current value:

```rust
let preferred = cranpose::local_system_languages().current();
let translator = rememberKeyed(preferred, |locales| translations.negotiate(locales));
ProvideTranslator(translator, || App());
```

Native app roots refresh this value after resume and Android configuration
changes. Android includes the app-specific language choice from system settings.
`system_languages()` returns a one-time snapshot outside composition. Embedded
hosts can supply ordered BCP 47 tags through `HostController::preferred_languages`.
Region and script tags remain available for negotiation; Unicode extensions do
not prevent a language match. An explicit application choice can take precedence
by supplying its translator instead of the negotiated one.

`Catalog::translator` and `Translator::format` also work without UI
composition, including background workers. Catalogs are immutable and shareable
across threads; construct a thread-owned translator on each worker so formatting
does not contend with the UI. Replace a catalog to install new resources; a provider observes
the replacement even when the selected language is unchanged.

Lookup tries negotiated languages, the configured fallback language, and then
the inline source. Each static source catalog retains one formatter per thread.
Each message carries its own source language, so an English
fallback uses English plural rules even when the requested language is Arabic.
Inline source defaults to English; specify `source_locale = "de"` for a German
source pattern. Source files used by generated accessors take their language
from the parent directory name.

## Message identity and extraction

Start with readable source text:

```rust
tr!("Save");
tr!("Open", context = "file action", comment = "Verb on a file menu");
tr!("Save changes", id = "editor-save");
```

Without an explicit ID, the ID is derived from the normalized source text and
context. Moving code does not change it; changing the wording does. Explicit
IDs survive wording changes. Different packages have separate namespaces.
`id`, `context`, `comment`, and `source_locale` are reserved macro options;
choose other names for interpolation arguments. Missing, extra, and duplicate
arguments are compile errors. For literal braces use Fluent string literals,
for example `{ "{" }`, rather than Rust format escapes.

From this repository, extract and validate with:

```sh
cargo run -p cranpose-localization --features tooling --bin cranpose-l10n -- \
  extract --source path/to/app/src --output path/to/app/locales/en/my-app.ftl
cargo run -p cranpose-localization --features tooling --bin cranpose-l10n -- \
  check --catalogs path/to/app/locales --fallback en
```

Published consumers can install `cranpose-l10n` with
`cargo install cranpose-localization --features tooling`. The same commands
then start with `cranpose-l10n`.

The CLI also audits likely untranslated UI literals in built-in Cranpose APIs
and app-configured widget arguments, and generates native locale declarations
and fixture labels from Fluent catalogs:

```sh
cranpose-l10n audit --source app/src --config app/locales/tooling.toml --check
cranpose-l10n native-fixtures --manifest app/locales/localization.toml \
  --catalogs app/locales --config app/locales/tooling.toml \
  --library-catalogs path/to/cranpose-ui/locales \
  --output platform/android/app/src/androidTest/assets/localization.json
```

The app config uses `[[widget]]` entries with a function `name` and translated
string `arguments` indexes. Its optional `[audit] ignore` list excludes app
branding or symbols that should remain literal. The `[native_fixture]` table
maps fixture labels to Fluent message IDs and names the app catalog `namespace`.
Use `namespace/message-id` for a label from another catalog namespace and pass
that dependency's catalog root with `--library-catalogs`. App resources take
precedence when both roots contain the same locale and namespace. Fixture
generation parses Fluent resources and rejects labels with placeables, since
native test labels must be static.

Extraction parses Rust tokens, including nested macros and code behind target
`cfg` attributes. It records source locations and translator guidance, combines
identical entries, and rejects conflicting explicit IDs. It updates the source
catalog while retaining handwritten Fluent entries and translator notes.
Previously extracted entries removed from code are removed from the source
catalog. Target-language files are never rewritten. Review source changes before
updating translations. Use `extract --check` in CI to reject a stale source
catalog and `check --allow-missing` when incomplete translations are intentional.

The extractor recognizes literal `tr!` and `message!` invocations. A wrapper macro that generates
translation calls from Rust macro parameters needs its messages defined in a
Fluent file and generated accessors instead.

The extractor also reads the crate's `build.rs` (in the source folder or the
one above it) for the usage reasons it declares, such as
`Use::microphone("…")`. The system shows them when it asks the person to
allow a service. `cranpose_capabilities::declare(…).emit()` finds their
translations in the crate's `locales` catalogs and writes
`<tag>.lproj/InfoPlist.strings` beside the usage plist; the watchOS packager
copies them into the bundle, and an iOS build copies them the same way.

## Plurals, grammar, and generated accessors

For a notice captured by an event callback, retain the message request and
format it when it appears. This lets an existing notice follow later language
changes:

```rust
let notice = message!("Saved {count} documents", count = 3);
// Inside composition:
Text(localized_message(&notice), modifier, style);
```

`message!` accepts the same source text, identifiers, and checked arguments as
`tr!`. Its `DeferredMessage` owns borrowed argument text and shares that storage
when cloned. It does not require composition at construction time.

For richer messages, write Fluent directly in a source file:

```ftl
files-remaining = { $count ->
    [one] One file remaining
   *[other] { $count } files remaining
    }
```

Generate Rust functions, with argument names and message names checked by Rust:

```rust
translation_messages!(pub mod messages, "locales/en/my-app.ftl");
Text(messages::files_remaining(count), modifier, style);
```

Hyphens become underscores. Colliding Rust function names are rejected.
Arguments accept Fluent-compatible text or numeric values; the accessor's
parameter list checks presence and uses alphabetical argument order. Pass numeric values to numeric
selectors. Terms and message references remain in the Fluent catalog, shared by
the generated accessors. Translators may introduce terms, reorder or omit
arguments, and add the plural categories their language needs; they cannot
require new application arguments.

Inline source also accepts Fluent select expressions when a small message is
more readable next to its component:

```rust
tr!("{ $count ->\n [one] One file\n *[other] { $count } files\n}", count = count);
```

Fluent's `NUMBER` builtin is supported. This API does not provide a date/time or
currency formatting service; prepare those values with an appropriate formatter.
It also does not turn translated text into markup or rich-text annotations.

## Framework strings and library overrides

Text-selection menus, caret-action menus, selection containers, default search
hints, and the tab-bar search accessory use the `cranpose-ui` namespace. English,
Spanish, French, German, Brazilian Portuguese, Russian, Serbian in Cyrillic (`sr`)
and Latin (`sr-Latn`), Turkish, Arabic, Hindi, Indonesian, Vietnamese, Thai,
Simplified Chinese, Japanese, and Korean catalogs are bundled only with localization
enabled. Application catalogs take precedence for matching messages; omitted
entries retain the library translation. For example `locales/fr/cranpose-ui.ftl`:

```ftl
copy = Copier le texte
```

Include the corresponding source-language namespace file to validate an
override's argument contract. A namespace without that file is accepted for
dependency overrides; its syntax and references are still checked.

Reusable libraries can expose a `Catalog`. Add it with
`application_catalog.with_fallback(&library_catalog)`. Both UI provider forms
add Cranpose's framework catalog automatically. Selection menus translate when
composed, and search specs use `placeholder: None` for a reactive default.
`Some(custom_text)` preserves an application's explicit hint. Tab labels accept
`SharedText`, `String`, and static literals; static literals do not allocate
when constructing a tab.

## Previewing and measuring

```rust
let locale = Locale::parse("en")?.with_preview(PreviewMode::Expanded);
let rtl = Locale::parse("en")?.with_preview(PreviewMode::Rtl);
```

Expanded preview adds accents and length. RTL preview applies bidi isolation and
an RTL layout default. It is a layout stress test, not an Arabic translation.
Supply fonts covering the selected scripts. The localization feature enables
script shaping and bidirectional text order in the shared text renderer. A
provider supplies the text locale unless a style explicitly sets its own locale
list. Rows, columns, boxes, flow rows, lazy lists, relative offsets, and liquid
tabs resolve placement using the current direction. Absolute offsets retain
physical coordinates. Custom draw and gesture code must define how it uses
direction; the provider cannot infer those coordinates.

The runnable example exercises language switching, interpolation, plurals,
menus, tab labels, accessibility labels, and both preview modes:

```sh
cargo run -p cranpose --example localization --features desktop,renderer-wgpu,localization
just test-localization
just bench-localization
```

Catalogs and inline sources are parsed once on first use. Create application
catalogs before starting the event loop; steady-state frames do not parse them.
Each composition position retains only its last result and
argument snapshot. Unchanged calls reuse annotated text; changing arguments
reuses the snapshot's storage. The cache reads the reactive translator before
looking for a hit. It is released with its composition position. APIs requiring
an owned `String` still copy shared content at that ownership boundary.

`localization` is off by default. Apps that do not enable it have no Fluent
runtime dependency. The benchmark compares repeated plain and localized text,
changing arguments, and language changes. Desktop benchmark results are
diagnostic only; performance acceptance requires the repository's comparison
against the last release on the slowest shipped physical device.
