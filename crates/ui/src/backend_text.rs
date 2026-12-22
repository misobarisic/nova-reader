//! Localized text the app backend builds itself, owned by `nova-reader-ui`
//! alongside the Slint UI and its translation catalogs.
//!
//! The `@tr("…")` catalogs (`crates/ui/translations/<lang>/LC_MESSAGES/
//! nova-reader-ui.po`) only reach `.slint` files, so the strings the Rust side
//! formats — download states, sync status, backup previews, relative dates —
//! are translated here. Fixed strings are keyed by their **English source**
//! ([`tr`]), the same convention as the catalogs; anything with a value
//! interpolated into it gets a small named helper so the sentence can be
//! reordered and pluralized for the target language.
//!
//! The language is remembered by [`set_language`] — called by the app when it
//! applies Settings → Display — so formatting a status string does not re-read
//! the settings blob. Default is English.
use std::sync::Mutex;

/// Interface language. Device-only (stored as an index in the appearance
/// preferences); English is the source language of every string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Croatian,
}

impl Language {
    /// Every language, in the order of the Settings → Display segments.
    pub const ALL: [Language; 2] = [Language::English, Language::Croatian];

    /// The language at a stored index; anything unknown falls back to English.
    pub fn from_index(index: i32) -> Self {
        usize::try_from(index)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or_default()
    }

    pub fn index(self) -> i32 {
        match self {
            Language::English => 0,
            Language::Croatian => 1,
        }
    }

    /// The bundled catalog code passed to `slint::select_bundled_translation`.
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Croatian => "hr",
        }
    }

    /// The language's name in that language (never translated).
    pub fn label(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Croatian => "Hrvatski",
        }
    }
}

/// What the UI is currently showing. Process-wide (not per-thread like the
/// Slint catalog state): worker threads format status text too.
static LANGUAGE: Mutex<Language> = Mutex::new(Language::English);

/// Remember the language the UI is showing. Called by the app.
pub fn set_language(language: Language) {
    *LANGUAGE.lock().unwrap_or_else(|e| e.into_inner()) = language;
}

/// The language the UI is showing.
pub fn language() -> Language {
    *LANGUAGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is the UI showing Croatian?
pub fn croatian() -> bool {
    language() == Language::Croatian
}

/// Run `f` with a language selected and restore the previous value. Serializes
/// the tests that share this process-wide state.
pub fn with_language<T>(language: Language, f: impl FnOnce() -> T) -> T {
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let previous = self::language();
    set_language(language);
    let out = f();
    set_language(previous);
    out
}

/// Croatian noun/adjective form for a count: 1 → singular (`stranica`), 2–4 →
/// paucal (`stranice`), everything else — including 11–14, which take the
/// genitive plural despite ending in 1–4 — the genitive plural (`stranica`).
fn plural(n: u64, one: &'static str, few: &'static str, many: &'static str) -> &'static str {
    if (11..=14).contains(&(n % 100)) {
        return many;
    }
    match n % 10 {
        1 => one,
        2..=4 => few,
        _ => many,
    }
}

/// Croatian for a fixed backend-built string; unknown keys stay English.
/// Returns an owned string so callers can keep composing it.
/// The Logs page header: how many lines it shows and the file.
pub fn logs_summary(lines: usize, path: &str) -> String {
    if croatian() {
        let n = lines as u64;
        format!(
            "{} {lines} {} · {path}",
            plural(n, "Posljednji", "Posljednja", "Posljednjih"),
            plural(n, "redak", "retka", "redaka"),
        )
    } else if lines == 1 {
        format!("Last line · {path}")
    } else {
        format!("Last {lines} lines · {path}")
    }
}

pub fn logs_folder_opened(path: &str) -> String {
    if croatian() {
        format!("Mapa zapisnika otvorena: {path}")
    } else {
        format!("Log folder opened: {path}")
    }
}

pub fn tr(message: &str) -> String {
    if croatian() {
        croatian_text(message).unwrap_or(message).to_owned()
    } else {
        message.to_owned()
    }
}

fn croatian_text(english: &str) -> Option<&'static str> {
    Some(match english {
        // ---- Logs page and About's last exit (ported from Nova) ----------
        "Log copied." => "Zapisnik je kopiran.",
        "Could not copy the log." => "Nije moguće kopirati zapisnik.",
        "No app can share the log." => "Nijedna aplikacija ne može podijeliti zapisnik.",
        "Log cleared." => "Zapisnik je obrisan.",
        "Could not clear the log." => "Nije moguće obrisati zapisnik.",
        "Could not read the log." => "Nije moguće pročitati zapisnik.",
        "Could not open the log folder." => "Nije moguće otvoriti mapu zapisnika.",
        "Nova Reader log" => "Zapisnik aplikacije Nova Reader",
        "Nova Reader crashed" => "Nova Reader se srušio",
        "Nova Reader stopped responding" => "Nova Reader je prestao reagirati",
        "The device ran low on memory" => "Uređaju je ponestalo memorije",
        "Android closed Nova Reader" => "Android je zatvorio Nova Reader",
        "Nova Reader closed unexpectedly" => "Nova Reader se neočekivano zatvorio",
        // ---- Fragments composed by callers --------------------------------
        " (disabled)" => " (onemogućeno)",
        "Ch." => "Pogl.",
        "Next:" => "Sljedeće:",
        "of" => "od",
        "offset" => "pomak",
        "new" => "novo",
        "new chapters" => "nova poglavlja",
        "chapters" => "poglavlja",
        "downloaded" => "preuzeto",
        "downloading" => "preuzima se",
        "failed" => "neuspjelo",
        "files" => "datoteka",
        "need attention" => "traži pažnju",
        "no network" => "bez mreže",
        "opened" => "otvoreno",
        "opened just now" => "otvoreno upravo sada",
        "ago" => "prije",
        "min" => "min",
        "h" => "h",
        "d" => "d",
        "original file" => "izvorna datoteka",
        "page" => "stranica",
        "paused" => "pauzirano",
        "queued" => "čeka",
        "records" => "zapisa",
        "retained deletions" => "zadržanih brisanja",
        "rows" => "redaka",
        "split page" => "podijeljena stranica",
        "unread" => "nepročitano",
        "waiting" => "čeka",
        "…" => "…",
        // ---- Section headings and captions --------------------------------
        "Library" => "Biblioteka",
        "Updates" => "Ažuriranja",
        "History" => "Povijest",
        "Browse" => "Pregledaj",
        "More" => "Više",
        "Make this reading space your own." => "Prilagodite ovaj prostor za čitanje sebi.",
        "Chapters" => "Poglavlja",
        "Reading position and downloads stay with you when a source goes away." => {
            "Mjesto čitanja i preuzimanja ostaju vam i kad izvor nestane."
        }
        "Downloads" => "Preuzimanja",
        "Your chapters, ready whenever you are." => "Vaša poglavlja, spremna kad god ste vi.",
        "Source settings" => "Postavke izvora",
        "Settings belong to this profile." => "Postavke pripadaju ovom profilu.",
        "Local chapters" => "Lokalna poglavlja",
        "Import chapter archives and image folders." => {
            "Uvezite arhive poglavlja i mape sa slikama."
        }
        "Settings" => "Postavke",
        "Categories" => "Kategorije",
        "Organize your library." => "Organizirajte svoju biblioteku.",
        "Data" => "Podaci",
        "Backup and import." => "Sigurnosna kopija i uvoz.",
        "About" => "O aplikaciji",
        "Information about Nova Reader." => "Informacije o aplikaciji Nova Reader.",
        "Reader" => "Čitač",
        // ---- Reading statuses and library ---------------------------------
        "All" => "Sve",
        "Automatic" => "Automatski",
        "Reading" => "Čitam",
        "Plan to read" => "Za pročitati",
        "Completed" => "Završeno",
        "Dropped" => "Odbačeno",
        "On hold" => "Na čekanju",
        "Ongoing" => "U tijeku",
        "On hiatus" => "Na stanci",
        "Cancelled" => "Otkazano",
        "Caught up" => "Sve pročitano",
        "Show" => "Prikaži",
        "Status" => "Status",
        "Genre" => "Žanr",
        "New chapters" => "Nova poglavlja",
        "Bookmarked" => "Sa zabilješkom",
        "Local" => "Lokalno",
        "Local files" => "Lokalne datoteke",
        "Unknown reading status" => "Nepoznat status čitanja",
        "Series" => "Serijal",
        "Collection" => "Zbirka",
        "Chapter" => "Poglavlje",
        "Page" => "Stranica",
        "Image" => "Slika",
        "Read" => "Pročitano",
        "Unread" => "Nepročitano",
        "Continue" => "Nastavite",
        "Continue chapter" => "Nastavite poglavlje",
        "Resume" => "Nastavite",
        "Start" => "Početak",
        "Start chapter" => "Počnite poglavlje",
        "Start reading" => "Počnite čitati",
        "Read again" => "Pročitajte ponovno",
        "Read first new" => "Pročitajte prvo novo",
        "Checked" => "Provjereno",
        "Library last checked" => "Biblioteka posljednji put provjerena",
        "Refresh your library to check for new chapters." => {
            "Osvježite biblioteku da provjerite ima li novih poglavlja."
        }
        "No chapters are available for this title." => "Za ovaj naslov nema dostupnih poglavlja.",
        "Title is no longer available." => "Naslov više nije dostupan.",
        "Title is no longer in your library." => "Naslov više nije u vašoj biblioteci.",
        "Unknown title action." => "Nepoznata radnja s naslovom.",
        "Showing saved metadata" => "Prikazani su spremljeni podaci",
        "Today" => "Danas",
        "Yesterday" => "Jučer",
        "Just now" => "Upravo sada",
        "Unknown date" => "Nepoznat datum",
        "Category added." => "Kategorija je dodana.",
        "A category with that name already exists." => "Kategorija s tim nazivom već postoji.",
        "Category is no longer available." => "Kategorija više nije dostupna.",
        "Group is no longer available" => "Grupa više nije dostupna",
        "Could not save chapter order" => "Nije moguće spremiti redoslijed poglavlja",
        "Chapter positions cleared." => "Položaji u poglavljima su izbrisani.",
        "Could not remove a chapter" => "Nije moguće ukloniti poglavlje",
        // ---- Reader ----------------------------------------------------------
        "Could not load next chapter" => "Nije moguće učitati sljedeće poglavlje",
        "Could not load previous chapter" => "Nije moguće učitati prethodno poglavlje",
        "Could not change fullscreen" => "Nije moguće promijeniti prikaz preko cijelog zaslona",
        "Could not save reading mode" => "Nije moguće spremiti način čitanja",
        "Could not read reader settings; using defaults" => {
            "Nije moguće pročitati postavke čitača; koriste se zadane"
        }
        "Could not save reader settings" => "Nije moguće spremiti postavke čitača",
        "Webtoon" => "Webtoon",
        "Any genre" => "Svi žanrovi",
        "Comic" => "Strip",
        "Long strip with gaps" => "Dugačka traka s razmacima",
        "Paged (left to right)" => "Po stranicama (slijeva nadesno)",
        "Paged (right to left)" => "Po stranicama (zdesna nalijevo)",
        "Paged (vertical)" => "Po stranicama (okomito)",
        "Left to right" => "Slijeva nadesno",
        "Right to left" => "Zdesna nalijevo",
        "Vertical" => "Okomito",
        "Split page" => "Podijeljena stranica",
        "Chapter image is unavailable" => "Slika poglavlja nije dostupna",
        "Chapter image dimensions are unavailable" => "Dimenzije slike poglavlja nisu dostupne",
        "Full-resolution image is unavailable offline" => {
            "Slika pune razlučivosti nije dostupna izvanmrežno"
        }
        "Invalid page inventory" => "Neispravan popis stranica",
        "No images are available" => "Nema dostupnih slika",
        "Could not load image" => "Nije moguće učitati sliku",
        "The source of this page is unavailable" => "Izvor ove stranice nije dostupan",
        "The cached copy is no longer available" => "Kopija iz predmemorije više nije dostupna",
        // ---- Image save, copy and screenshots ------------------------------
        "Another image action is active" => "Druga radnja sa slikom je u tijeku",
        "Another image export is active" => "Drugi izvoz slike je u tijeku",
        "Image action cancelled" => "Radnja sa slikom je otkazana",
        "Operation cancelled" => "Radnja je otkazana",
        "Preparing image…" => "Priprema slike…",
        "Image saved." => "Slika je spremljena.",
        "Image copied to clipboard." => "Slika je kopirana u međuspremnik.",
        "Image already exists; nothing saved." => "Slika već postoji; ništa nije spremljeno.",
        "Image is no longer available" => "Slika više nije dostupna",
        "Cannot access image clipboard" => "Nije moguće pristupiti međuspremniku slika",
        "Cannot allocate an image filename" => "Nije moguće dodijeliti naziv datoteke slike",
        "Cannot clean staged image" => "Nije moguće očistiti pripremljenu sliku",
        "Cannot configure WebP encoder" => "Nije moguće konfigurirati WebP koder",
        "Cannot copy image" => "Nije moguće kopirati sliku",
        "Cannot create image folder" => "Nije moguće stvoriti mapu za slike",
        "Cannot decode clipboard image" => "Nije moguće dekodirati sliku iz međuspremnika",
        "Cannot decode image for compression" => "Nije moguće dekodirati sliku za kompresiju",
        "Cannot encode AVIF image" => "Nije moguće kodirati AVIF sliku",
        "Cannot encode JPEG XL image" => "Nije moguće kodirati JPEG XL sliku",
        "Cannot encode image" => "Nije moguće kodirati sliku",
        "Cannot export page image" => "Nije moguće izvesti sliku stranice",
        "Cannot publish saved image" => "Nije moguće objaviti spremljenu sliku",
        "Cannot replace saved image" => "Nije moguće zamijeniti spremljenu sliku",
        "Cannot stage image" => "Nije moguće pripremiti sliku",
        "Cannot stage saved image" => "Nije moguće pripremiti spremljenu sliku",
        "Cannot start image export" => "Nije moguće pokrenuti izvoz slike",
        "Cannot write saved image" => "Nije moguće zapisati spremljenu sliku",
        "Clipboard pixels cannot be saved without encoding" => {
            "Pikseli iz međuspremnika ne mogu se spremiti bez kodiranja"
        }
        "Clipboard worker stopped" => "Pozadinski proces međuspremnika je zaustavljen",
        "Image export worker failed" => "Pozadinski proces izvoza slike nije uspio",
        "Image export worker stopped" => "Pozadinski proces izvoza slike je zaustavljen",
        "Invalid image filename" => "Neispravan naziv datoteke slike",
        "Pictures directory is unavailable" => "Mapa sa slikama nije dostupna",
        "Unsupported image export format" => "Nepodržan format izvoza slike",
        "Unsupported page image format" => "Nepodržan format slike stranice",
        "Image exceeds byte limit" => "Slika premašuje ograničenje veličine",
        "Image exceeds the configured file size limit" => {
            "Slika premašuje postavljeno ograničenje veličine datoteke"
        }
        "Compressed image exceeds decode admission" => {
            "Komprimirana slika premašuje dopušteno za dekodiranje"
        }
        "Compressed image exceeds encoded byte limit" => {
            "Komprimirana slika premašuje ograničenje kodirane veličine"
        }
        "AVIF screenshot exceeds decode admission" => {
            "AVIF snimka zaslona premašuje dopušteno za dekodiranje"
        }
        "JPEG XL screencap exceeds decode admission" => {
            "JPEG XL snimka zaslona premašuje dopušteno za dekodiranje"
        }
        "JPEG compression cannot preserve image transparency" => {
            "JPEG kompresija ne može sačuvati prozirnost slike"
        }
        "JPEG supports image dimensions up to 65535 pixels" => {
            "JPEG podržava dimenzije slike do 65535 piksela"
        }
        "WebP supports image dimensions up to 16383 pixels" => {
            "WebP podržava dimenzije slike do 16383 piksela"
        }
        "Reader screencap exceeds the image size limit" => {
            "Snimka zaslona čitača premašuje ograničenje veličine slike"
        }
        "Reader screencap is unavailable" => "Snimka zaslona čitača nije dostupna",
        "Screenshot dimensions exceed supported limits" => {
            "Dimenzije snimke zaslona premašuju podržana ograničenja"
        }
        "Screenshot pixels do not match its dimensions" => {
            "Pikseli snimke zaslona ne odgovaraju njezinim dimenzijama"
        }
        "The screenshot format cannot hold this page, so it was written as PNG." => {
            "Format snimke zaslona ne može sadržavati ovu stranicu pa je zapisana kao PNG."
        }
        "Capture geometry unavailable" => "Geometrija snimke nije dostupna",
        "Capture naming unavailable" => "Imenovanje snimke nije dostupno",
        "Incoming capture pages exceed the memory limit. Extend a smaller area." => {
            "Dolazne stranice snimke premašuju ograničenje memorije. Proširite manje područje."
        }
        "No artwork in the selected area." => "U odabranom području nema crteža.",
        "Could not read screenshot settings; using defaults." => {
            "Nije moguće pročitati postavke snimki zaslona; koriste se zadane."
        }
        "Could not save screenshot settings" => "Nije moguće spremiti postavke snimki zaslona",
        "Downloads again" => "Ponovno se preuzima",
        "Cached copy" => "Kopija iz predmemorije",
        "Downloaded copy" => "Preuzeta kopija",
        "Imported file" => "Uvezena datoteka",
        "Original from source" => "Izvornik s izvora",
        // ---- Image limits, storage and cache --------------------------------
        "Enter a positive whole number in every field" => {
            "Unesite pozitivan cijeli broj u svako polje"
        }
        "Encoded image limit must be between 1 and 1024 MiB" => {
            "Ograničenje kodirane slike mora biti između 1 i 1024 MiB"
        }
        "Image width limit must be between 1 and 1048576 pixels" => {
            "Ograničenje širine slike mora biti između 1 i 1048576 piksela"
        }
        "Image height limit must be between 1 and 1048576 pixels" => {
            "Ograničenje visine slike mora biti između 1 i 1048576 piksela"
        }
        "Image pixel limit must be between 1 and 1024 megapixels" => {
            "Ograničenje broja piksela mora biti između 1 i 1024 megapiksela"
        }
        "Decoded image limit must be between 1 and 2048 MiB" => {
            "Ograničenje dekodirane slike mora biti između 1 i 2048 MiB"
        }
        "Image limits saved. New image operations use these limits." => {
            "Ograničenja slika su spremljena. Nove radnje sa slikama koriste ta ograničenja."
        }
        "Could not save image limits" => "Nije moguće spremiti ograničenja slika",
        "Could not read image storage settings; using defaults." => {
            "Nije moguće pročitati postavke pohrane slika; koriste se zadane."
        }
        "Could not save image storage settings" => "Nije moguće spremiti postavke pohrane slika",
        "Could not save addon compression settings" => {
            "Nije moguće spremiti postavke kompresije dodatka"
        }
        "Invalid addon compression quality" => "Neispravna kvaliteta kompresije dodatka",
        "Image cache cleared." => "Predmemorija slika je očišćena.",
        "Image cache worker unavailable." => "Pozadinski proces predmemorije slika nije dostupan.",
        "Could not clear image cache" => "Nije moguće očistiti predmemoriju slika",
        "Viewed chapter cache" => "Predmemorija pregledanih poglavlja",
        "Cached" => "U predmemoriji",
        "Not cached yet" => "Još nije u predmemoriji",
        "Thumbnails removed" => "Uklonjene minijature",
        "Temporary chapter files removed" => "Privremene datoteke poglavlja su uklonjene",
        "Original" => "Izvorno",
        "Unlimited" => "Neograničeno",
        "WebP lossless" => "WebP bez gubitaka",
        "WebP lossy" => "WebP s gubicima",
        "JPEG XL lossless" => "JPEG XL bez gubitaka",
        "JPEG XL lossy" => "JPEG XL s gubicima",
        "PNG" => "PNG",
        "JPEG" => "JPEG",
        "WebP" => "WebP",
        "AVIF" => "AVIF",
        // ---- Downloads -------------------------------------------------------
        "Download" => "Preuzmite",
        "Downloaded" => "Preuzeto",
        "Downloading" => "Preuzimanje",
        "Downloading chapter" => "Preuzimanje poglavlja",
        "Downloading chapters" => "Preuzimanje poglavlja",
        "Preparing downloads…" => "Priprema preuzimanja…",
        "Waiting to download" => "Čeka na preuzimanje",
        "Waiting to retry" => "Čeka se ponovni pokušaj",
        "Queued" => "Čeka",
        "Paused" => "Pauzirano",
        "Failed" => "Neuspjelo",
        "Downloads paused" => "Preuzimanja su pauzirana",
        "Downloads failed" => "Preuzimanja nisu uspjela",
        "Download deleted." => "Preuzimanje je izbrisano.",
        "Downloads deleted." => "Preuzimanja su izbrisana.",
        "Removed from history" => "Uklonjeno iz povijesti",
        "Read downloads deleted." => "Pročitana preuzimanja su izbrisana.",
        "Deleted downloads are removed from this device; download again to read offline." => {
            "Izbrisana preuzimanja uklanjaju se s ovog uređaja; ponovno ih preuzmite za izvanmrežno čitanje."
        }
        "Nothing left to download." => "Nema više ničega za preuzimanje.",
        "This chapter is already downloading" => "Ovo se poglavlje već preuzima",
        "This chapter is already in the download queue" => {
            "Ovo je poglavlje već u redu za preuzimanje"
        }
        "This chapter is not fully downloaded yet" => "Ovo poglavlje još nije potpuno preuzeto",
        "Not enough download storage. Delete some downloads and try again." => {
            "Nema dovoljno prostora za preuzimanja. Izbrišite neka preuzimanja i pokušajte ponovno."
        }
        "Pause or cancel this download and wait for it to stop before deleting it." => {
            "Pauzirajte ili otkažite ovo preuzimanje i pričekajte da se zaustavi prije brisanja."
        }
        "Imported local chapters cannot be deleted as downloads." => {
            "Uvezena lokalna poglavlja ne mogu se izbrisati kao preuzimanja."
        }
        "Could not save download cleanup settings" => {
            "Nije moguće spremiti postavke čišćenja preuzimanja"
        }
        // ---- Sources and addons ----------------------------------------------
        "Source" => "Izvor",
        "Source unavailable" => "Izvor nije dostupan",
        "Source settings saved." => "Postavke izvora su spremljene.",
        "Catalogue settings saved." => "Postavke kataloga su spremljene.",
        "Source advertised an invalid identity" => "Izvor je naveo neispravan identitet",
        "Invalid source identity" => "Neispravan identitet izvora",
        "Invalid addon identity" => "Neispravan identitet dodatka",
        "Unknown source action" => "Nepoznata radnja izvora",
        "Enable this source to browse it." => "Omogućite ovaj izvor da biste ga pregledavali.",
        "Install and choose a source first." => "Najprije instalirajte i odaberite izvor.",
        "The source returned no new titles. Retry to load this page again." => {
            "Izvor nije vratio nove naslove. Pokušajte ponovno učitati ovu stranicu."
        }
        "Pinned" => "Prikvačeno",
        "Unpinned" => "Otkvačeno",
        "You can pin up to 1,000 sources." => "Možete prikvačiti najviše 1.000 izvora.",
        "Could not read source visibility; using defaults." => {
            "Nije moguće pročitati vidljivost izvora; koriste se zadane."
        }
        "Could not save source visibility" => "Nije moguće spremiti vidljivost izvora",
        "All languages" => "Svi jezici",
        "Multi" => "Više jezika",
        "Unknown language" => "Nepoznat jezik",
        "English" => "Engleski",
        "Korean" => "Korejski",
        "Japanese" => "Japanski",
        "Chinese" => "Kineski",
        "Chinese (Simplified)" => "Kineski (pojednostavljeni)",
        "Chinese (Traditional)" => "Kineski (tradicionalni)",
        "Spanish" => "Španjolski",
        "Spanish (Latin America)" => "Španjolski (Latinska Amerika)",
        "Portuguese" => "Portugalski",
        "Portuguese (Brazil)" => "Portugalski (Brazil)",
        "French" => "Francuski",
        "German" => "Njemački",
        "Russian" => "Ruski",
        "Arabic" => "Arapski",
        "Indonesian" => "Indonezijski",
        "Vietnamese" => "Vijetnamski",
        "Thai" => "Tajski",
        "Italian" => "Talijanski",
        "Turkish" => "Turski",
        "Polish" => "Poljski",
        "Ukrainian" => "Ukrajinski",
        "Dutch" => "Nizozemski",
        "Czech" => "Češki",
        "Hungarian" => "Mađarski",
        "Romanian" => "Rumunjski",
        "Bengali" => "Bengalski",
        "Hindi" => "Hindski",
        "Persian" => "Perzijski",
        "Hebrew" => "Hebrejski",
        "Malay" => "Malajski",
        "Tagalog" => "Tagaloški",
        "Filipino" => "Filipinski",
        "Any" => "Svejedno",
        "Include" => "Uključi",
        "Exclude" => "Isključi",
        "Choose an addon ZIP file…" => "Odaberite ZIP datoteku dodatka…",
        "Reading addon ZIP…" => "Čitanje ZIP datoteke dodatka…",
        "The addon ZIP could not be read" => "Nije moguće pročitati ZIP datoteku dodatka",
        "The addon ZIP exceeds the 8 MiB size limit" => {
            "ZIP datoteka dodatka premašuje ograničenje veličine od 8 MiB"
        }
        "Addon installed. Choose Popular or Latest to browse." => {
            "Dodatak je instaliran. Odaberite Popularno ili Najnovije za pregledavanje."
        }
        "Addon installed. Turn on Show adult sources to select it." => {
            "Dodatak je instaliran. Uključite Prikaži izvore za odrasle da biste ga odabrali."
        }
        "Could not install addon" => "Nije moguće instalirati dodatak",
        "Remove addon" => "Uklonite dodatak",
        "Remove this addon? Its sources will no longer be available." => {
            "Ukloniti ovaj dodatak? Njegovi izvori više neće biti dostupni."
        }
        "Installed disabled; enable it in Browse" => {
            "Instaliran je onemogućen; omogućite ga u Pregledaj"
        }
        "Updated addon needs explicit enabling before use." => {
            "Ažurirani dodatak treba izričito omogućiti prije upotrebe."
        }
        "Addons awaiting permission approval in Browse" => {
            "Dodaci čekaju odobrenje dopuštenja u Pregledaj"
        }
        "Could not publish addon settings" => "Nije moguće objaviti postavke dodatka",
        "Addon transfers failed" => "Prijenos dodataka nije uspio",
        "Addon transfers pending" => "Prijenos dodataka je na čekanju",
        "Kept the version installed here" => "Zadržana je verzija instalirana ovdje",
        "Reinstall needed; settings are skipped" => {
            "Potrebna je ponovna instalacija; postavke su preskočene"
        }
        "Some addon settings are no longer supported by" => {
            "Neke postavke dodatka više ne podržava"
        }
        "Could not apply settings of" => "Nije moguće primijeniti postavke dodatka",
        // ---- Appearance and settings choices -------------------------------
        "Default" => "Zadano",
        "Could not read appearance" => "Nije moguće pročitati izgled",
        "Could not read appearance preferences; using defaults." => {
            "Nije moguće pročitati postavke izgleda; koriste se zadane."
        }
        "Could not save appearance" => "Nije moguće spremiti izgled",
        "Could not read settings" => "Nije moguće pročitati postavke",
        "Follow global default" => "Prati globalno zadano",
        "Grid" => "Mreža",
        "List" => "Popis",
        "Screen" => "Zaslon",
        "Width" => "Širina",
        "Height" => "Visina",
        "Recently added" => "Nedavno dodano",
        "Title" => "Naslov",
        "Unread chapters" => "Nepročitana poglavlja",
        "Last read" => "Posljednje pročitano",
        "Latest chapter" => "Najnovije poglavlje",
        "Rounded" => "Zaobljeno",
        "Soft" => "Meko",
        "Square" => "Ravno",
        "Pill" => "Kapsula",
        "Underline" => "Podcrtano",
        "Sliding track" => "Klizna traka",
        "Purple" => "Ljubičasta",
        "Orange" => "Narančasta",
        "Blue" => "Plava",
        "Teal" => "Tirkizna",
        "Rose" => "Ružičasta",
        "Cyan" => "Cijan",
        "Amber" => "Jantarna",
        "Lime" => "Limeta",
        "Accent-tinted" => "Ton naglaska",
        "True black" => "Prava crna",
        "Cover" => "Naslovnica",
        "Chapter page" => "Stranica poglavlja",
        "Device" => "Uređaj",
        "Ask" => "Pitaj",
        "Overwrite" => "Prepiši",
        "Do nothing" => "Ne radi ništa",
        "Black" => "Crna",
        "Dark" => "Tamno",
        "White" => "Bijela",
        "Sepia" => "Sepija",
        "Paper" => "Papir",
        "System" => "Sustav",
        "Free" => "Slobodno",
        "Portrait" => "Uspravno",
        "Landscape" => "Položeno",
        "Locked portrait" => "Zaključano uspravno",
        "Locked landscape" => "Zaključano položeno",
        "Reverse portrait" => "Obrnuto uspravno",
        "Off" => "Isključeno",
        "On" => "Uključeno",
        // ---- Sync ------------------------------------------------------------
        "Add a peer to start syncing" => "Dodajte drugi uređaj da sinkronizacija započne",
        "A QR scan is already active" => "QR skeniranje je već u tijeku",
        "Camera scanning is available on Android only." => {
            "Skeniranje kamerom dostupno je samo na Androidu."
        }
        "Connecting to the other device…" => "Povezivanje s drugim uređajem…",
        "Invite ready; it expires in 15 minutes." => "Pozivnica je spremna; istječe za 15 minuta.",
        "Paired with" => "Upareno s uređajem",
        "A device removed this connection" => "Uređaj je uklonio ovu vezu",
        "Copied" => "Kopirano",
        "Could not copy" => "Nije moguće kopirati",
        "Could not add device" => "Nije moguće dodati uređaj",
        "Could not create invite" => "Nije moguće stvoriti pozivnicu",
        "Could not scan invite" => "Nije moguće skenirati pozivnicu",
        "Invalid invite" => "Neispravna pozivnica",
        "Could not read sync status" => "Nije moguće pročitati stanje sinkronizacije",
        "Could not save sync settings" => "Nije moguće spremiti postavke sinkronizacije",
        "Could not start sync" => "Nije moguće pokrenuti sinkronizaciju",
        "Could not sync addons" => "Nije moguće sinkronizirati dodatke",
        "Could not apply synced changes" => "Nije moguće primijeniti sinkronizirane promjene",
        "Could not apply synced settings" => "Nije moguće primijeniti sinkronizirane postavke",
        "Starting sync…" => "Pokretanje sinkronizacije…",
        "Syncing…" => "Sinkronizacija…",
        "Last synced" => "Posljednja sinkronizacija",
        "Last sync failed" => "Posljednja sinkronizacija nije uspjela",
        "Not synced yet" => "Još nije sinkronizirano",
        "Not received yet" => "Još nije primljeno",
        "Never connected" => "Nikad se nije povezao",
        "Applied locally; peer delivery is unknown" => {
            "Primijenjeno lokalno; nije poznato je li isporučeno drugom uređaju"
        }
        "Pending local application" => "Čeka primjenu na ovom uređaju",
        "Skipped unsupported values" => "Preskočene su nepodržane vrijednosti",
        // ---- Profiles ----------------------------------------------------------
        "New profile" => "Novi profil",
        "Last used" => "Posljednje korišteno",
        "At least one profile must remain." => "Mora ostati barem jedan profil.",
        "Enter a profile name of up to 64 characters." => {
            "Unesite naziv profila s najviše 64 znaka."
        }
        "The profile you were using was deleted on another device." => {
            "Profil koji ste koristili izbrisan je na drugom uređaju."
        }
        "This profile no longer exists." => "Ovaj profil više ne postoji.",
        "Switch to another profile before deleting this one." => {
            "Prije brisanja ovog profila prijeđite na drugi."
        }
        "No profile is available." => "Nijedan profil nije dostupan.",
        // ---- Backup, import and recovery ---------------------------------------
        "Backup saved." => "Sigurnosna kopija je spremljena.",
        "Backup imported." => "Sigurnosna kopija je uvezena.",
        "Choose something to export." => "Odaberite nešto za izvoz.",
        "Nothing would change." => "Ništa se ne bi promijenilo.",
        "Into profile" => "U profil",
        "Files to change" => "Datoteke za promjenu",
        "Files to copy" => "Datoteke za kopiranje",
        "Imported" => "Uvezeno",
        "Undo" => "Poništi",
        "Import" => "Uvezi",
        "Delete" => "Izbrišite",
        "Undo of the last import" => "Poništavanje posljednjeg uvoza",
        "There is no import to undo" => "Nema uvoza za poništavanje",
        "Import these changes? They sync to your paired devices, and any removals do too. You can undo the last three imports." => {
            "Uvesti ove promjene? Sinkroniziraju se na vaše uparene uređaje, kao i sva uklanjanja. Posljednja tri uvoza možete poništiti."
        }
        "Undo this import? Changes made by the undo, including removals, sync to your paired devices." => {
            "Poništiti ovaj uvoz? Promjene koje poništavanje napravi, uključujući uklanjanja, sinkroniziraju se na vaše uparene uređaje."
        }
        "The data changed while the preview was open. Rebuild the preview before importing." => {
            "Podaci su se promijenili dok je pregled bio otvoren. Ponovno pripremite pregled prije uvoza."
        }
        "The target profile changed; rebuild the preview" => {
            "Odredišni profil se promijenio; ponovno pripremite pregled"
        }
        "The target profile was deleted" => "Odredišni profil je izbrisan",
        "Delete these recovery copies permanently? You will no longer be able to undo these imports." => {
            "Trajno izbrisati ove kopije za oporavak? Te uvoze više nećete moći poništiti."
        }
        "Recovery copies changed. Review them again before deleting." => {
            "Kopije za oporavak su promijenjene. Ponovno ih pregledajte prije brisanja."
        }
        "Recovery copies deleted." => "Kopije za oporavak su izbrisane.",
        "Category assignments omitted because their categories are unavailable" => {
            "Dodjele kategorija su izostavljene jer njihove kategorije nisu dostupne"
        }
        "Reading progress" => "Napredak čitanja",
        "Bookmarks" => "Oznake",
        "Reader and app settings" => "Postavke čitača i aplikacije",
        "Per-title settings" => "Postavke pojedinih naslova",
        "Addon settings" => "Postavke dodataka",
        "Addon credentials" => "Vjerodajnice dodataka",
        "Per-device sync overrides" => "Iznimke sinkronizacije po uređaju",
        "Addon packages" => "Paketi dodataka",
        "This device's settings" => "Postavke ovog uređaja",
        "Downloaded chapters" => "Preuzeta poglavlja",
        "Local imports" => "Lokalni uvozi",
        "Titles you follow, their category assignments and cached chapter lists." => {
            "Naslovi koje pratite, njihove kategorije i spremljeni popisi poglavlja."
        }
        "Your category names. Categories match by name." => {
            "Nazivi vaših kategorija. Kategorije se podudaraju po nazivu."
        }
        "Where you stopped in each chapter and whether it is read." => {
            "Gdje ste stali u svakom poglavlju i je li pročitano."
        }
        "The chapters you read recently." => "Poglavlja koja ste nedavno čitali.",
        "Saved places in chapters, with notes." => "Spremljena mjesta u poglavljima, s bilješkama.",
        "Appearance, reader defaults, adult content, source shortcuts and download cleanup." => {
            "Izgled, zadane postavke čitača, sadržaj za odrasle, prečaci izvora i čišćenje preuzimanja."
        }
        "Reading mode, layout, chapter order and presentation chosen for single titles." => {
            "Način čitanja, raspored, redoslijed poglavlja i prikaz odabrani za pojedine naslove."
        }
        "Each addon's configuration and hidden catalogues, without credentials." => {
            "Konfiguracija i skriveni katalozi svakog dodatka, bez vjerodajnica."
        }
        "Tokens and passwords of your addons, saved in plain text." => {
            "Tokeni i lozinke vaših dodataka, spremljeni kao običan tekst."
        }
        "Settings this device keeps to itself instead of following your account." => {
            "Postavke koje ovaj uređaj zadržava za sebe umjesto da prati vaš račun."
        }
        "The installed addon files. They are installed disabled and need enabling in Browse." => {
            "Instalirane datoteke dodataka. Instaliraju se onemogućene i treba ih omogućiti u Pregledaj."
        }
        "Image limits and storage, screenshot options and per-addon compression." => {
            "Ograničenja i pohrana slika, opcije snimki zaslona i kompresija po dodatku."
        }
        "Finished downloads, copied as they are. This can make the backup very large." => {
            "Dovršena preuzimanja, kopirana kakva jesu. Sigurnosna kopija tako može postati vrlo velika."
        }
        "Chapters you imported from files and folders. Their library entries are in Library." => {
            "Poglavlja koja ste uvezli iz datoteka i mapa. Njihovi unosi su u Biblioteci."
        }
        // ---- In-app updates ------------------------------------------------------
        "Allow Nova Reader to install apps in Android settings, then come back." => {
            "Dopustite aplikaciji Nova Reader instaliranje aplikacija u postavkama sustava Android, pa se vratite."
        }
        "Android's installer is ready. Confirm there to finish updating." => {
            "Instalacijski program sustava Android je spreman. Potvrdite ondje za dovršetak ažuriranja."
        }
        "Could not start Android's installer." => {
            "Nije moguće pokrenuti instalacijski program sustava Android."
        }
        "Could not start the update. Try again." => {
            "Nije moguće pokrenuti ažuriranje. Pokušajte ponovno."
        }
        "Not enough free disk space for the update." => {
            "Nema dovoljno slobodnog prostora na disku za ažuriranje."
        }
        "Not enough free storage for the update." => {
            "Nema dovoljno slobodne pohrane za ažuriranje."
        }
        "Nova Reader can't update itself here." => {
            "Aplikacija Nova Reader ovdje se ne može sama ažurirati."
        }
        "Nova Reader can't update itself here. The release page was opened." => {
            "Aplikacija Nova Reader ovdje se ne može sama ažurirati. Otvorena je stranica izdanja."
        }
        "Nova Reader was updated. Restart to use the new version." => {
            "Aplikacija Nova Reader je ažurirana. Ponovno je pokrenite za novu verziju."
        }
        "Restarting Nova Reader to finish the update…" => {
            "Ponovno pokretanje aplikacije Nova Reader radi dovršetka ažuriranja…"
        }
        "The download did not match the release. Try again." => {
            "Preuzeta datoteka ne odgovara izdanju. Pokušajte ponovno."
        }
        "The folder can't be written to, so Nova Reader can't update itself here." => {
            "U mapu se ne može pisati, pa se aplikacija Nova Reader ovdje ne može sama ažurirati."
        }
        "The update could not be downloaded." => "Ažuriranje nije moguće preuzeti.",
        "The update could not be downloaded. Check your connection and try again." => {
            "Ažuriranje nije moguće preuzeti. Provjerite vezu i pokušajte ponovno."
        }
        "This release has no file for Nova Reader's in-app updater." => {
            "Ovo izdanje nema datoteku za ugrađeni alat za ažuriranje aplikacije Nova Reader."
        }
        "Ready" => "Spremno",
        _ => return None,
    })
}

pub fn download_progress(chapters: usize, completed: usize, total: usize) -> String {
    if croatian() {
        let label = plural(chapters as u64, "poglavlje", "poglavlja", "poglavlja");
        let pages = plural(total as u64, "stranica", "stranice", "stranica");
        return format!("{chapters} {label} · {completed} / {total} {pages}");
    }
    let label = if chapters == 1 { "chapter" } else { "chapters" };
    format!("{chapters} {label} · {completed} / {total} pages")
}
pub fn chapter_count(unread: usize, total: usize) -> String {
    if croatian() {
        let label = plural(total as u64, "poglavlje", "poglavlja", "poglavlja");
        return format!("{unread} nepročitano · {total} {label}");
    }
    format!("{unread} unread · {total} chapters")
}
pub fn image_cache_usage(bytes: u64, files: usize) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    if croatian() {
        let label = plural(files as u64, "slika", "slike", "slika");
        return format!("{mib:.1} MiB · {files} {label} u predmemoriji").replace('.', ",");
    }
    format!("{mib:.1} MiB · {files} cached images")
}
/// A file size for save summaries: KiB below one MiB, MiB with one decimal above.
pub fn file_size(bytes: usize) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    if (bytes as f64) < MIB {
        format!("{} KiB", bytes.div_ceil(1024))
    } else if croatian() {
        format!("{:.1} MiB", bytes as f64 / MIB).replace('.', ",")
    } else {
        format!("{:.1} MiB", bytes as f64 / MIB)
    }
}
pub fn image_cache_clear_failed(error: &str) -> String {
    format!("{}: {error}", tr("Could not clear image cache"))
}
/// Count-aware nouns. Pieces like `{n} {"chapters"}` read "1 chapters", so
/// callers pass the number and get the whole phrase.
pub fn chapters_label(count: usize) -> String {
    if croatian() {
        return format!(
            "{count} {}",
            plural(count as u64, "poglavlje", "poglavlja", "poglavlja")
        );
    }
    if count == 1 {
        "1 chapter".to_owned()
    } else {
        format!("{count} chapters")
    }
}
pub fn pages_label(count: usize) -> String {
    if croatian() {
        return format!(
            "{count} {}",
            plural(count as u64, "stranica", "stranice", "stranica")
        );
    }
    if count == 1 {
        "1 page".to_owned()
    } else {
        format!("{count} pages")
    }
}
/// Undo bar: `Removed “Berserk” from your library`.
pub fn removed_from_library(title: &str) -> String {
    if croatian() {
        format!("„{title}” uklonjeno iz biblioteke")
    } else {
        format!("Removed “{title}” from your library")
    }
}
/// Undo bar for a Library selection's status: `"3 titles set to Completed"`;
/// `None` is the automatic status.
pub fn titles_status_set(count: usize, status: Option<&str>) -> String {
    let titles = titles_label(count);
    match (croatian(), status) {
        (true, Some(status)) => format!("Status „{}” postavljen za {titles}", tr(status)),
        (true, None) => format!("Automatski status postavljen za {titles}"),
        (false, Some(status)) => format!("{titles} set to {status}"),
        (false, None) => format!("{titles} set to automatic status"),
    }
}
/// Undo bar for a Library selection marked read or unread, with how many
/// selected titles have no chapters to mark: `"3 titles marked read"`.
pub fn titles_marked_read(count: usize, read: bool, without_chapters: usize) -> String {
    let n = count as u64;
    let marked = if croatian() {
        format!(
            "{} {} kao {}",
            titles_label(count),
            plural(n, "označen", "označena", "označeno"),
            if read {
                plural(n, "pročitan", "pročitana", "pročitano")
            } else {
                plural(n, "nepročitan", "nepročitana", "nepročitano")
            }
        )
    } else {
        let state = if read { "read" } else { "unread" };
        format!("{} marked {state}", titles_label(count))
    };
    match (without_chapters, croatian()) {
        (0, _) => marked,
        (n, true) => format!("{marked}, {n} bez poglavlja"),
        (1, false) => format!("{marked}, 1 has no chapters"),
        (n, false) => format!("{marked}, {n} have no chapters"),
    }
}
/// Undo bar for a removed Library selection: `"3 titles removed"`.
pub fn titles_removed(count: usize) -> String {
    if croatian() {
        format!(
            "{} {}",
            titles_label(count),
            plural(count as u64, "uklonjen", "uklonjena", "uklonjeno")
        )
    } else {
        format!("{} removed", titles_label(count))
    }
}
/// Undo bar for a Library selection's categories, each with whether it was
/// added: `"3 titles added to “Weekend”"`.
pub fn titles_categories_set(count: usize, changed: &[(String, bool)]) -> String {
    let n = count as u64;
    let titles = titles_label(count);
    match (croatian(), changed) {
        (true, [(name, true)]) => format!(
            "{titles} {} u „{name}”",
            plural(n, "dodan", "dodana", "dodano")
        ),
        (true, [(name, false)]) => format!(
            "{titles} {} iz „{name}”",
            plural(n, "uklonjen", "uklonjena", "uklonjeno")
        ),
        (true, _) => format!("Kategorije promijenjene za {titles}"),
        (false, [(name, true)]) => format!("{titles} added to “{name}”"),
        (false, [(name, false)]) => format!("{titles} removed from “{name}”"),
        (false, _) => format!("Categories changed for {titles}"),
    }
}
/// Pick for me: `"Manga · 24 chapters"`, or whichever of the two is known.
pub fn pick_facts(kind: Option<&str>, chapters: usize) -> String {
    let chapters = (chapters > 0).then(|| chapters_label(chapters));
    let facts: Vec<String> = kind.map(tr).into_iter().chain(chapters).collect();
    facts.join(" · ")
}
pub fn titles_label(count: usize) -> String {
    if croatian() {
        return format!(
            "{count} {}",
            plural(count as u64, "naslov", "naslova", "naslova")
        );
    }
    if count == 1 {
        "1 title".to_owned()
    } else {
        format!("{count} titles")
    }
}
/// Plural-aware elapsed-time phrases; callers pass the number, not a unit word.
/// Croatian "prije" takes the genitive: 1 minute, 2 minute, 5 minuta.
pub fn minutes_ago(count: u64) -> String {
    if croatian() {
        return format!(
            "prije {count} {}",
            plural(count, "minute", "minute", "minuta")
        );
    }
    if count == 1 {
        "1 minute ago".to_owned()
    } else {
        format!("{count} minutes ago")
    }
}
pub fn hours_ago(count: u64) -> String {
    if croatian() {
        return format!("prije {count} {}", plural(count, "sata", "sata", "sati"));
    }
    if count == 1 {
        "1 hour ago".to_owned()
    } else {
        format!("{count} hours ago")
    }
}
pub fn days_ago(count: u64) -> String {
    if croatian() {
        return format!("prije {count} {}", plural(count, "dana", "dana", "dana"));
    }
    if count == 1 {
        "1 day ago".to_owned()
    } else {
        format!("{count} days ago")
    }
}
/// Source picker: when a source was last opened, `unit` being "min", "h" or "d".
pub fn opened_ago(amount: i64, unit: &str) -> String {
    if croatian() {
        format!("otvoreno prije {amount} {}", tr(unit))
    } else {
        format!("opened {amount} {unit} ago")
    }
}
/// Update download line: `"Downloading… 12 of 48 MB"`.
pub fn update_download_progress(done: u64, total: u64) -> String {
    let (done, total) = (done / (1024 * 1024), total / (1024 * 1024));
    if croatian() {
        format!("Preuzimanje… {done} od {total} MB")
    } else {
        format!("Downloading… {done} of {total} MB")
    }
}
/// Android pickers and the QR scanner report a user backing out as an error
/// string. That is a choice, not a failure, so callers stay silent for it.
/// Matched on the raw (English) platform text, never on translated text.
pub fn is_user_cancel(raw: &str) -> bool {
    matches!(
        raw,
        "Document selection cancelled" | "Image action cancelled" | "QR scan cancelled"
    )
}
/// Raw lower-layer failures (sync, storage, platform) are shown through the
/// same translation entry point as every other backend message.
pub fn error(raw: &str) -> String {
    tr(raw)
}
/// Store errors are developer wording; show readers an actionable sentence.
/// Unknown messages pass through unchanged.
pub fn download_error(raw: &str) -> String {
    if raw.starts_with("chapter already queued") {
        tr("This chapter is already in the download queue")
    } else if raw.contains("download quota exceeded") {
        tr("Not enough download storage. Delete some downloads and try again.")
    } else if raw.starts_with("chapter already running") {
        tr("This chapter is already downloading")
    } else if raw.contains("not fully available offline") {
        tr("This chapter is not fully downloaded yet")
    } else {
        tr(raw)
    }
}
/// Status shown after "Refresh library" when some sources could not answer.
pub fn library_refresh_failed(failed: usize) -> String {
    if croatian() {
        let label = plural(
            failed as u64,
            "osvježavanje izvora nije uspjelo",
            "osvježavanja izvora nisu uspjela",
            "osvježavanja izvora nije uspjelo",
        );
        return format!("{failed} {label}. Spremljena poglavlja ostaju dostupna.");
    }
    let label = if failed == 1 {
        "source refresh"
    } else {
        "source refreshes"
    };
    format!("{failed} {label} failed. Saved chapters remain available.")
}
/// Source picker suffix for an addon the user switched off.
pub fn disabled_suffix() -> String {
    tr(" (disabled)")
}
/// Confirmation body for removing downloaded chapters from this device.
pub fn download_delete_prompt(count: usize, size: &str) -> String {
    format!(
        "{} ({size}). {}",
        chapters_label(count),
        tr("Deleted downloads are removed from this device; download again to read offline.")
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_are_singular_for_one() {
        with_language(Language::English, || {
            assert_eq!(chapters_label(1), "1 chapter");
            assert_eq!(pages_label(1), "1 page");
            assert_eq!(titles_label(1), "1 title");
            assert_eq!(pages_label(0), "0 pages");
            assert_eq!(chapters_label(2), "2 chapters");
        });
    }
    #[test]
    fn user_cancellation_is_not_an_error() {
        assert!(is_user_cancel("Document selection cancelled"));
        assert!(is_user_cancel("QR scan cancelled"));
        assert!(!is_user_cancel("Android returned no document path"));
    }
    #[test]
    fn elapsed_time_is_singular_for_one() {
        with_language(Language::English, || {
            assert_eq!(minutes_ago(1), "1 minute ago");
            assert_eq!(hours_ago(1), "1 hour ago");
            assert_eq!(days_ago(1), "1 day ago");
            assert_eq!(hours_ago(5), "5 hours ago");
        });
    }
    #[test]
    fn raw_store_errors_are_mapped() {
        with_language(Language::English, || {
            assert!(
                !download_error("chapter already queued; retry existing job or cancel first")
                    .contains(';')
            );
            assert_eq!(
                download_error("download quota exceeded"),
                "Not enough download storage. Delete some downloads and try again."
            );
            assert_eq!(download_error("HTTP 503"), "HTTP 503");
        });
    }
    #[test]
    fn croatian_uses_three_plural_forms() {
        with_language(Language::Croatian, || {
            assert_eq!(pages_label(1), "1 stranica");
            assert_eq!(pages_label(3), "3 stranice");
            assert_eq!(pages_label(5), "5 stranica");
            assert_eq!(pages_label(12), "12 stranica");
            assert_eq!(pages_label(21), "21 stranica");
            assert_eq!(titles_label(22), "22 naslova");
            assert_eq!(minutes_ago(2), "prije 2 minute");
            assert_eq!(minutes_ago(11), "prije 11 minuta");
        });
    }
    #[test]
    fn library_selection_and_pick_texts_follow_the_count() {
        let changed = [("Weekend".to_owned(), true)];
        with_language(Language::English, || {
            assert_eq!(
                titles_status_set(1, None),
                "1 title set to automatic status"
            );
            assert_eq!(
                titles_status_set(3, Some("Completed")),
                "3 titles set to Completed"
            );
            assert_eq!(titles_marked_read(3, true, 0), "3 titles marked read");
            assert_eq!(
                titles_marked_read(1, false, 2),
                "1 title marked unread, 2 have no chapters"
            );
            assert_eq!(titles_removed(2), "2 titles removed");
            assert_eq!(
                titles_categories_set(2, &changed),
                "2 titles added to “Weekend”"
            );
            assert_eq!(pick_facts(Some("Manga"), 24), "Manga · 24 chapters");
            assert_eq!(pick_facts(Some("Manga"), 0), "Manga");
            assert_eq!(pick_facts(None, 1), "1 chapter");
        });
        with_language(Language::Croatian, || {
            assert_eq!(
                titles_status_set(2, Some("Completed")),
                "Status „Završeno” postavljen za 2 naslova"
            );
            assert_eq!(
                titles_marked_read(5, true, 1),
                "5 naslova označeno kao pročitano, 1 bez poglavlja"
            );
            assert_eq!(
                titles_marked_read(1, false, 0),
                "1 naslov označen kao nepročitan"
            );
            assert_eq!(titles_removed(3), "3 naslova uklonjena");
            assert_eq!(
                titles_categories_set(2, &changed),
                "2 naslova dodana u „Weekend”"
            );
            assert_eq!(pick_facts(Some("Comic"), 3), "Strip · 3 poglavlja");
        });
    }
    #[test]
    fn croatian_translates_known_text_and_keeps_unknown() {
        with_language(Language::Croatian, || {
            assert_eq!(tr("Downloads"), "Preuzimanja");
            assert_eq!(tr("HTTP 503"), "HTTP 503");
            assert_eq!(disabled_suffix(), " (onemogućeno)");
        });
        with_language(Language::English, || {
            assert_eq!(tr("Downloads"), "Downloads");
        });
    }
    #[test]
    fn language_indices_round_trip() {
        for language in Language::ALL {
            assert_eq!(Language::from_index(language.index()), language);
        }
        assert_eq!(Language::from_index(7), Language::English);
        assert_eq!(Language::from_index(-1), Language::English);
        assert_eq!(Language::Croatian.code(), "hr");
    }
}
