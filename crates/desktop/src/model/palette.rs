//! What stands in the panels that are operated with a few letters and the arrow keys: search, commands, models, presets
//! and what can be done with a conversation.

use blance_money::text;

use super::{Act, Conversation, ConversationId, Looks, Overlay, Place, Preset, PresetId, State, View, when};

/// One line of a panel.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub title: String,
    /// Beside the title in second ink: a price, a time, the words that were found.
    pub note: String,
    /// The shortcut that does the same without the panel, for the platform it runs on.
    pub keys: Option<&'static str>,
    /// This is what is chosen now.
    pub chosen: bool,
    pub act: Act,
}

/// A group of lines with a name. The first one often needs none.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub groups: Vec<(&'static str, Vec<Item>)>,
}

impl Palette {
    /// All lines in the order in which the arrow keys pass them.
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.groups.iter().flat_map(|g| &g.1)
    }

    /// Nothing matches.
    pub fn is_empty(&self) -> bool {
        self.groups.iter().all(|g| g.1.is_empty())
    }
}

/// The name of a shortcut as the keyboard of this platform writes it.
pub const fn keys(other: &'static str, mac: &'static str) -> &'static str {
    if cfg!(target_os = "macos") { mac } else { other }
}

fn item(title: impl Into<String>, act: Act) -> Item {
    Item { title: title.into(), note: String::new(), keys: None, chosen: false, act }
}

impl Item {
    fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    fn keys(mut self, keys: &'static str) -> Self {
        self.keys = Some(keys);
        self
    }

    fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    /// Every word of the question begins somewhere in the title or the note.
    fn fits(&self, words: &str) -> bool {
        let text = format!("{} {}", self.title, self.note).to_lowercase();
        words
            .to_lowercase()
            .split_whitespace()
            .all(|word| text.match_indices(word).any(|(at, _)| !text[..at].ends_with(char::is_alphanumeric)))
    }
}

impl State {
    /// The lines of the panel that is open; `None` when it is a panel with a form.
    pub fn palette(&self, dark: bool) -> Option<Palette> {
        let words = self.query.trim();
        let mut groups = match self.overlay.as_ref()? {
            Overlay::Palette => return Some(self.search(words, dark)),
            Overlay::Models(place) => vec![("", self.model_items(place))],
            Overlay::Presets(place) => vec![("", self.preset_items(place))],
            Overlay::Actions(id) => vec![("", self.actions(id))],
            _ => return None,
        };
        for group in &mut groups {
            group.1.retain(|i| i.fits(words));
        }
        Some(Palette { groups })
    }

    fn search(&self, words: &str, dark: bool) -> Palette {
        const MOST: usize = 8;
        let w = self.words();
        let line = |c: &Conversation, note: String| item(&c.title, Act::Open(c.id.clone())).note(note);
        let time = |c: &Conversation| when::moment(c.changed_at, self.now, &self.account.zone, w.0);
        let mut commands = self.commands(dark);
        if words.is_empty() {
            let recent = self.listed().into_iter().take(MOST).map(|c| line(c, time(c))).collect();
            return Palette {
                groups: vec![(w.t("Conversations", "Percakapan"), recent), (w.t("Commands", "Perintah"), commands)],
            };
        }
        let live = |c: &&Conversation| !self.deleted.contains(&c.id);
        let mut by_name: Vec<&Conversation> =
            self.conversations.values().filter(live).filter(|c| item(&c.title, Act::Close).fits(words)).collect();
        by_name.sort_by_key(|c| std::cmp::Reverse(c.changed_at));
        by_name.truncate(MOST);
        let in_texts = self
            .found
            .iter()
            .filter_map(|f| self.conversations.get(&f.conversation).map(|c| (c, f)))
            .filter(|(c, _)| live(c))
            .take(MOST)
            // The signs of Markdown say nothing in a line of plain text.
            .map(|(c, f)| line(c, f.snippet.replace(['*', '`', '#'], "")))
            .collect();
        commands.retain(|i| i.fits(words));
        Palette {
            groups: vec![
                (w.t("Conversations", "Percakapan"), by_name.into_iter().map(|c| line(c, time(c))).collect()),
                (w.t("In the text", "Di dalam teks"), in_texts),
                (w.t("Commands", "Perintah"), commands),
            ],
        }
    }

    fn commands(&self, dark: bool) -> Vec<Item> {
        let w = self.words();
        let place = self.place();
        let mut out = vec![
            item(w.t("New conversation", "Percakapan baru"), Act::New).keys(keys("Ctrl N", "Cmd N")),
            item(w.t("Choose model", "Pilih model"), Act::Show(Overlay::Models(place.clone())))
                .keys(keys("Ctrl Shift M", "Cmd Shift M")),
            item(w.t("Choose preset", "Pilih preset"), Act::Show(Overlay::Presets(place))),
            item(w.t("Home", "Beranda"), Act::Go(View::Home)).note(w.t("balance and requests", "saldo dan permintaan")),
            item(w.t("Keys", "Kunci"), Act::Go(View::Keys))
                .note(w.t("caps, new key, pause", "batas, kunci baru, jeda")),
            item(w.t("Add credit", "Tambah saldo"), Act::AddCredit).note(w.t("opens the website", "membuka situs web")),
            item(w.t("Settings", "Pengaturan"), Act::Go(View::Settings)).keys(keys("Ctrl ,", "Cmd ,")),
            item(w.t("Keyboard shortcuts", "Pintasan papan ketik"), Act::Show(Overlay::Shortcuts))
                .keys(keys("Ctrl /", "Cmd /")),
        ];
        let looks = if dark {
            item(w.t("Light theme", "Tema terang"), Act::Looks(Looks::Light))
        } else {
            item(w.t("Dark theme", "Tema gelap"), Act::Looks(Looks::Dark))
        };
        out.push(looks.keys(keys("Ctrl Shift L", "Cmd Shift L")));
        if let Some(conversation) = self.current() {
            out.push(
                item(w.t("Find in this conversation", "Cari di percakapan ini"), Act::OpenFind)
                    .keys(keys("Ctrl F", "Cmd F")),
            );
            out.extend(self.actions(&conversation.id));
        }
        out
    }

    fn actions(&self, id: &ConversationId) -> Vec<Item> {
        let w = self.words();
        let Some(c) = self.conversations.get(id) else { return Vec::new() };
        let mut out = vec![
            item(w.t("Rename", "Ganti nama"), Act::Show(Overlay::Rename(id.clone()))),
            item(if c.pinned { w.t("Unpin", "Lepas sematan") } else { w.t("Pin", "Sematkan") }, Act::Pin(id.clone())),
            item(
                if c.archived {
                    w.t("Take out of the archive", "Keluarkan dari arsip")
                } else {
                    w.t("Archive", "Arsipkan")
                },
                Act::Archive(id.clone()),
            ),
        ];
        if c.read_only {
            out.clear();
        }
        // The window asks for the place; an empty path says that it has not yet.
        let export = |as_| Act::Export { conversation: Some(id.clone()), as_, to: std::path::PathBuf::new() };
        out.push(item(w.t("Export as Markdown", "Ekspor sebagai Markdown"), export(super::Export::Markdown)));
        out.push(item(w.t("Export as JSON", "Ekspor sebagai JSON"), export(super::Export::Json)));
        out.push(
            item(w.t("Delete", "Hapus"), Act::Delete(id.clone()))
                .note(w.t("can be undone for 10 seconds", "bisa dibatalkan selama 10 detik")),
        );
        out
    }

    fn model_items(&self, place: &Place) -> Vec<Item> {
        let w = self.words();
        let now = self.model(place);
        self.models()
            .into_iter()
            .map(|m| {
                let price = format!(
                    "{} {}, {} {}",
                    text::rate(m.price.input_idr_per_mtok),
                    w.t("in", "masuk"),
                    text::rate(m.price.output_idr_per_mtok),
                    w.t("out", "keluar"),
                );
                let note =
                    if m.available { price } else { w.t("not available now", "sedang tidak tersedia").to_owned() };
                item(&m.name, Act::PickModel { place: place.clone(), model: m.id.clone() })
                    .note(note)
                    .chosen(now == Some(m.id.as_str()))
            })
            .collect()
    }

    fn preset_items(&self, place: &Place) -> Vec<Item> {
        let w = self.words();
        let now = self.preset(place).map(|p| p.id.clone());
        let pick = |preset| Act::PickPreset { place: place.clone(), preset };
        let none = item(w.t("No preset", "Tanpa preset"), pick(None)).chosen(now.is_none());
        let saved = self.presets.iter().map(|p| {
            let model = p.model.as_ref().map(|m| self.account.model(m).map_or(m.as_str(), |m| m.name.as_str()));
            item(&p.name, pick(Some(p.id.clone()))).note(model.unwrap_or_default()).chosen(now.as_ref() == Some(&p.id))
        });
        let new = item(w.t("New preset", "Preset baru"), Act::Show(Overlay::Preset(self.empty_preset())));
        std::iter::once(none).chain(saved).chain([new]).collect()
    }

    /// A preset to fill in. It gets its id when it is saved.
    pub fn empty_preset(&self) -> Preset {
        Preset {
            id: PresetId::new(""),
            name: String::new(),
            model: None,
            instructions: String::new(),
            longest: None,
            files: Vec::new(),
        }
    }
}

/// All shortcuts, for the panel that lists them and for the test that they are all bound.
pub fn shortcuts(w: super::Words) -> Vec<(&'static str, &'static str)> {
    vec![
        (keys("Enter", "Return"), w.t("Send", "Kirim")),
        ("Shift Enter", w.t("New line", "Baris baru")),
        ("Esc", w.t("Stop the answer, or close what is open", "Hentikan jawaban, atau tutup yang terbuka")),
        (keys("Ctrl N", "Cmd N"), w.t("New conversation", "Percakapan baru")),
        (keys("Ctrl W", "Cmd W"), w.t("Close the window", "Tutup jendela")),
        (keys("Ctrl K", "Cmd K"), w.t("Search conversations and commands", "Cari percakapan dan perintah")),
        (keys("Ctrl F", "Cmd F"), w.t("Find in this conversation", "Cari di percakapan ini")),
        (keys("Ctrl 1 to 9", "Cmd 1 to 9"), w.t("Open a conversation", "Buka percakapan")),
        ("Ctrl Tab", w.t("Next conversation", "Percakapan berikutnya")),
        (keys("Ctrl Shift M", "Cmd Shift M"), w.t("Choose model", "Pilih model")),
        (keys("Ctrl Shift A", "Cmd Shift A"), w.t("Attach files", "Lampirkan file")),
        ("Up", w.t("Edit the last question, in an empty field", "Ubah pertanyaan terakhir, di kolom kosong")),
        (keys("Ctrl Shift C", "Cmd Shift C"), w.t("Copy the last answer", "Salin jawaban terakhir")),
        (keys("Ctrl Shift K", "Cmd Shift K"), w.t("Copy the last code", "Salin kode terakhir")),
        (keys("Ctrl Shift L", "Cmd Shift L"), w.t("Light or dark", "Terang atau gelap")),
        (keys("Ctrl + and -", "Cmd + and -"), w.t("Text size", "Ukuran teks")),
        (keys("Ctrl 0", "Cmd 0"), w.t("Normal text size", "Ukuran teks normal")),
        (keys("Ctrl ,", "Cmd ,"), w.t("Settings", "Pengaturan")),
        (keys("Ctrl /", "Cmd /"), w.t("This list", "Daftar ini")),
        ("F6", w.t("Move between list, conversation and field", "Pindah antara daftar, percakapan, dan kolom")),
    ]
}
