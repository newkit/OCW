//! How much memory the graphics card has (spec 11.4.2 *The card's
//! memory*): read once at the start, on a thread of its own, for the card
//! the app really draws with. The result is [`GraphicsCard`] – shown by the
//! console's `gpu` and `perf memory` and logged once.
//!
//! Each system has its [`CardReader`]s, asked in order until one knows the
//! card's size:
//!
//! - **Linux:** the files amdgpu keeps for each card in `/sys/class/drm`
//!   (the card found by its PCI address). No other driver writes the size
//!   into a file, so for those the Vulkan driver is asked for the card's
//!   memory heaps.
//! - **Windows:** DXGI's list of adapters (found by maker and model number,
//!   whether the app draws with Vulkan or Direct3D 12).
//! - **macOS:** Metal's recommended working set of the device.
//!
//! No answer, a broken file, a zero, a crashed reader: the size is not
//! known and counts as 4 GB. Until the answer is there it is not known
//! either; nothing waits for it.
//!
//! The workspace forbids unsafe code; [`system`] alone calls the graphics
//! drivers.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use bevy::prelude::*;
use bevy::render::renderer::{RenderAdapter, RenderAdapterInfo};
use ocw_client::graphics_memory::{GraphicsMemory, MemoryKind};
use ocw_ui::quality::GraphicsCard;
use wgpu::DeviceType;

/// The adapter the app draws with, as the renderer describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Adapter {
    name: String,
    /// PCI maker and model number.
    vendor: u32,
    device: u32,
    /// PCI address (`0000:03:00.0`); empty where the driver gives none.
    pci: String,
    kind: DeviceType,
}

impl From<&wgpu::AdapterInfo> for Adapter {
    fn from(i: &wgpu::AdapterInfo) -> Self {
        Self {
            name: i.name.clone(),
            vendor: i.vendor,
            device: i.device,
            pci: i.device_pci_bus_id.clone(),
            kind: i.device_type,
        }
    }
}

/// Which card a [`Card`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Which {
    /// The one that draws: the reader asked the app's own adapter.
    #[cfg_attr(windows, allow(dead_code))]
    Drawing,
    /// One of the computer's cards.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Pci {
        vendor: u32,
        device: u32,
        /// Empty where the system does not tell it.
        address: String,
    },
}

/// A card's memory as a reader found it, bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Card {
    which: Which,
    /// Set aside for the card alone (an integrated one has a small part).
    own: Option<u64>,
    /// The computer's memory it may use besides.
    shared: Option<u64>,
}

/// One way to learn the memory of the computer's cards.
trait CardReader: Send {
    /// Where its numbers come from, for the line people see.
    fn source(&self) -> &'static str;
    /// The cards it can see; empty if it cannot tell.
    fn cards(&self) -> Vec<Card>;
}

/// The memory `adapter` can use, from the cards one reader found: its own
/// for a dedicated card, both parts together for an integrated one.
/// `None`: not among them, or no size.
fn memory_of(adapter: &Adapter, cards: &[Card]) -> Option<u64> {
    let size = |c: &Card| {
        let own = c.own.unwrap_or(0);
        let bytes = match adapter.kind {
            DeviceType::IntegratedGpu => own.saturating_add(c.shared.unwrap_or(0)),
            _ => own,
        };
        (bytes > 0).then_some(bytes)
    };
    if let Some(c) = cards.iter().find(|c| c.which == Which::Drawing) {
        return size(c);
    }
    let same_model = |c: &&Card| {
        matches!(&c.which, Which::Pci { vendor, device, .. }
            if (*vendor, *device) == (adapter.vendor, adapter.device))
    };
    let at_address = cards.iter().find(|c| {
        matches!(&c.which, Which::Pci { address, .. }
            if !address.is_empty() && address.eq_ignore_ascii_case(&adapter.pci))
    });
    match at_address {
        Some(c) => size(c),
        // Two cards of one model and no address to tell them apart: the
        // smaller one, which is never too much.
        None => cards
            .iter()
            .filter(same_model)
            .filter(|c| {
                adapter.pci.is_empty()
                    || matches!(&c.which, Which::Pci { address, .. } if address.is_empty())
            })
            .filter_map(size)
            .min(),
    }
}

/// The adapter's memory from the first reader that knows it.
fn read(adapter: &Adapter, readers: &[Box<dyn CardReader>]) -> GraphicsMemory {
    if adapter.kind == DeviceType::Cpu {
        return GraphicsMemory::unknown(&adapter.name, "drawn by the processor, no graphics card");
    }
    let kind = match adapter.kind {
        DeviceType::DiscreteGpu => Some(MemoryKind::Dedicated),
        DeviceType::IntegratedGpu => Some(MemoryKind::Shared),
        _ => None,
    };
    readers
        .iter()
        .find_map(|r| {
            Some(GraphicsMemory {
                card: adapter.name.clone(),
                bytes: Some(memory_of(adapter, &r.cards())?),
                kind,
                source: r.source().into(),
            })
        })
        .unwrap_or_else(|| GraphicsMemory {
            kind,
            ..GraphicsMemory::unknown(&adapter.name, "the system does not tell it")
        })
}

/// amdgpu's files for each card, below a `/sys/class/drm` folder.
#[cfg(any(target_os = "linux", test))]
struct AmdgpuFiles(std::path::PathBuf);

#[cfg(any(target_os = "linux", test))]
impl CardReader for AmdgpuFiles {
    fn source(&self) -> &'static str {
        "amdgpu's files"
    }

    fn cards(&self) -> Vec<Card> {
        let Ok(dir) = std::fs::read_dir(&self.0) else {
            return Vec::new();
        };
        dir.flatten()
            // `card1`, not its outputs (`card1-DP-1`) or `renderD128`.
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .and_then(|n| n.strip_prefix("card"))
                    .is_some_and(|n| n.parse::<u32>().is_ok())
            })
            .filter_map(|e| {
                let device = e.path().join("device");
                let file = |name: &str| std::fs::read_to_string(device.join(name)).ok();
                let bytes = |name: &str| file(name)?.trim().parse::<u64>().ok();
                Some(Card {
                    which: pci_of(&file("uevent")?)?,
                    own: bytes("mem_info_vram_total"),
                    shared: bytes("mem_info_gtt_total"),
                })
            })
            .collect()
    }
}

/// The PCI card in a device's `uevent` file.
#[cfg(any(target_os = "linux", test))]
fn pci_of(uevent: &str) -> Option<Which> {
    let field = |key: &str| uevent.lines().find_map(|l| l.strip_prefix(key));
    let (vendor, device) = field("PCI_ID=")?.trim().split_once(':')?;
    Some(Which::Pci {
        vendor: u32::from_str_radix(vendor, 16).ok()?,
        device: u32::from_str_radix(device, 16).ok()?,
        address: field("PCI_SLOT_NAME=")?.trim().to_owned(),
    })
}

/// The readers that call the system's graphics drivers: the app's only
/// unsafe code beside `winconsole`.
#[allow(unsafe_code)]
mod system {
    use super::*;

    /// This system's readers, in the order they are asked.
    pub fn readers(adapter: RenderAdapter) -> Vec<Box<dyn CardReader>> {
        #[cfg(target_os = "linux")]
        return vec![
            Box::new(AmdgpuFiles("/sys/class/drm".into())),
            Box::new(VulkanHeaps(adapter)),
        ];
        #[cfg(windows)]
        {
            let _ = adapter;
            vec![Box::new(Dxgi)]
        }
        #[cfg(target_os = "macos")]
        return vec![Box::new(MetalWorkingSet(adapter))];
        #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
        {
            let _ = adapter;
            Vec::new()
        }
    }

    /// The memory heaps the Vulkan driver reports for the app's adapter.
    #[cfg(target_os = "linux")]
    struct VulkanHeaps(RenderAdapter);

    #[cfg(target_os = "linux")]
    impl CardReader for VulkanHeaps {
        fn source(&self) -> &'static str {
            "the Vulkan driver"
        }

        fn cards(&self) -> Vec<Card> {
            // SAFETY: the adapter is only asked, never destroyed; the guard
            // keeps it and its instance alive during the call.
            let Some(a) = (unsafe { self.0.as_hal::<wgpu::hal::api::Vulkan>() }) else {
                return Vec::new();
            };
            // SAFETY: the physical device belongs to this instance, and the
            // query may be made from any thread.
            let memory = unsafe {
                a.shared_instance()
                    .raw_instance()
                    .get_physical_device_memory_properties(a.raw_physical_device())
            };
            let heaps = &memory.memory_heaps[..memory.memory_heap_count as usize];
            // VK_MEMORY_HEAP_DEVICE_LOCAL_BIT = 1.
            let sum = |local: bool| {
                heaps
                    .iter()
                    .filter(|h| (h.flags.as_raw() & 1 == 1) == local)
                    .fold(0u64, |s, h| s.saturating_add(h.size))
            };
            vec![Card {
                which: Which::Drawing,
                own: Some(sum(true)),
                shared: Some(sum(false)),
            }]
        }
    }

    /// The adapters DXGI lists.
    #[cfg(windows)]
    struct Dxgi;

    #[cfg(windows)]
    impl CardReader for Dxgi {
        fn source(&self) -> &'static str {
            "DXGI"
        }

        fn cards(&self) -> Vec<Card> {
            use windows::Win32::Graphics::Dxgi::{
                CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
            };
            // SAFETY: no arguments; the factory counts its own references.
            let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
                return Vec::new();
            };
            (0..)
                // SAFETY: any index may be asked; past the last adapter the
                // call returns an error, which ends the list.
                .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
                // SAFETY: fills a description of its own.
                .filter_map(|a| unsafe { a.GetDesc1() }.ok())
                .filter(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
                .map(|d| Card {
                    which: Which::Pci {
                        vendor: d.VendorId,
                        device: d.DeviceId,
                        address: String::new(),
                    },
                    own: Some(d.DedicatedVideoMemory as u64),
                    shared: Some(d.SharedSystemMemory as u64),
                })
                .collect()
        }
    }

    /// What Metal recommends the app's device to use at most.
    #[cfg(target_os = "macos")]
    struct MetalWorkingSet(RenderAdapter);

    #[cfg(target_os = "macos")]
    impl CardReader for MetalWorkingSet {
        fn source(&self) -> &'static str {
            "Metal's recommended working set"
        }

        fn cards(&self) -> Vec<Card> {
            use objc2_metal::MTLDevice as _;
            // SAFETY: the adapter is only asked, never destroyed; the guard
            // keeps it alive during the call.
            let Some(a) = (unsafe { self.0.as_hal::<wgpu::hal::api::Metal>() }) else {
                return Vec::new();
            };
            vec![Card {
                which: Which::Drawing,
                own: Some(a.raw_device().recommendedMaxWorkingSetSize()),
                shared: None,
            }]
        }
    }
}

/// The reading thread's answer, until it is there.
#[derive(Resource)]
struct Reading {
    card: String,
    answer: Mutex<Receiver<GraphicsMemory>>,
}

impl Reading {
    /// Starts the thread; a thread that cannot start or panics hangs up,
    /// which [`take_answer`] takes as "not known".
    fn start(adapter: Adapter, readers: Vec<Box<dyn CardReader>>) -> Self {
        let (tx, rx) = channel();
        let card = adapter.name.clone();
        let spawned = std::thread::Builder::new()
            .name("ocw-graphics-memory".into())
            .spawn(move || {
                let from = std::time::Instant::now();
                let memory = read(&adapter, &readers);
                debug!("graphics memory read in {:?}", from.elapsed());
                let _ = tx.send(memory);
            });
        if let Err(e) = spawned {
            warn!("graphics memory: no thread: {e}");
        }
        Self {
            card,
            answer: Mutex::new(rx),
        }
    }
}

fn start_reading(
    mut commands: Commands,
    info: Option<Res<RenderAdapterInfo>>,
    adapter: Option<Res<RenderAdapter>>,
) {
    // Without a renderer (tests) there is no card to read.
    let (Some(info), Some(adapter)) = (info, adapter) else {
        return;
    };
    let reading = Reading::start((&**info).into(), system::readers(adapter.clone()));
    commands.insert_resource(GraphicsCard(GraphicsMemory::unknown(
        &reading.card,
        "not read yet",
    )));
    commands.insert_resource(reading);
}

/// Takes the answer when it is there (never waits), logs it once.
fn take_answer(mut commands: Commands, reading: Res<Reading>) {
    let answer = reading
        .answer
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .try_recv();
    let memory = match answer {
        Ok(m) => m,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => {
            GraphicsMemory::unknown(&reading.card, "reading it failed")
        }
    };
    info!("{}", memory.line());
    commands.insert_resource(GraphicsCard(memory));
    commands.remove_resource::<Reading>();
}

pub struct GraphicsMemoryPlugin;

impl Plugin for GraphicsMemoryPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, start_reading)
            .add_systems(Update, take_answer.run_if(resource_exists::<Reading>));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const GB: u64 = 1 << 30;

    fn adapter(name: &str, pci: &str, ids: (u32, u32), kind: DeviceType) -> Adapter {
        Adapter {
            name: name.into(),
            vendor: ids.0,
            device: ids.1,
            pci: pci.into(),
            kind,
        }
    }

    /// The laptop with two cards: files recorded there (2026-12-23).
    const BIG: (u32, u32) = (0x1002, 0x7480);
    const SMALL: (u32, u32) = (0x1002, 0x15bf);
    fn big() -> Adapter {
        adapter("Big", "0000:03:00.0", BIG, DeviceType::DiscreteGpu)
    }
    fn small() -> Adapter {
        adapter("Small", "0000:c4:00.0", SMALL, DeviceType::IntegratedGpu)
    }

    fn card_files(root: &Path, card: &str, id: &str, slot: &str, files: &[(&str, &str)]) {
        let d = root.join(card).join("device");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("uevent"),
            format!(
                "DRIVER=amdgpu\nPCI_CLASS=30000\nPCI_ID={id}\nPCI_SUBSYS_ID=F111:0007\nPCI_SLOT_NAME={slot}\n"
            ),
        )
        .unwrap();
        for (name, text) in files {
            std::fs::write(d.join(name), text).unwrap();
        }
    }

    fn two_cards(root: &Path) {
        card_files(
            root,
            "card1",
            "1002:7480",
            "0000:03:00.0",
            &[
                ("mem_info_vram_total", "8573157376\n"),
                ("mem_info_gtt_total", "16450813952\n"),
            ],
        );
        card_files(
            root,
            "card2",
            "1002:15BF",
            "0000:c4:00.0",
            &[
                ("mem_info_vram_total", "536870912\n"),
                ("mem_info_gtt_total", "16450813952\n"),
            ],
        );
        // Beside them: outputs and render nodes.
        std::fs::create_dir_all(root.join("card1-DP-1")).unwrap();
        std::fs::create_dir_all(root.join("renderD128")).unwrap();
        std::fs::write(root.join("version"), "drm 1.1.0\n").unwrap();
    }

    fn files(root: &Path) -> Vec<Box<dyn CardReader>> {
        vec![Box::new(AmdgpuFiles(root.into()))]
    }

    /// A made-up reader.
    struct Fixed(&'static str, Vec<Card>);
    impl CardReader for Fixed {
        fn source(&self) -> &'static str {
            self.0
        }
        fn cards(&self) -> Vec<Card> {
            self.1.clone()
        }
    }

    fn card(ids: (u32, u32), own: u64, shared: u64) -> Card {
        Card {
            which: Which::Pci {
                vendor: ids.0,
                device: ids.1,
                address: String::new(),
            },
            own: Some(own),
            shared: Some(shared),
        }
    }

    #[test]
    fn with_two_cards_the_one_that_draws_counts() {
        let dir = tempfile::tempdir().unwrap();
        two_cards(dir.path());
        let m = read(&big(), &files(dir.path()));
        assert_eq!(m.bytes, Some(8_573_157_376));
        assert_eq!(m.kind, Some(MemoryKind::Dedicated));
        assert_eq!(m.source, "amdgpu's files");
        // Integrated: its small part and what it may take of the computer's.
        let m = read(&small(), &files(dir.path()));
        assert_eq!(m.bytes, Some(536_870_912 + 16_450_813_952));
        assert_eq!(m.kind, Some(MemoryKind::Shared));
    }

    /// A card at an address the files do not know is not another card of
    /// the same model.
    #[test]
    fn a_card_the_files_do_not_know_is_not_taken_for_another() {
        let dir = tempfile::tempdir().unwrap();
        two_cards(dir.path());
        let mut other = big();
        other.pci = "0000:09:00.0".into();
        assert_eq!(read(&other, &files(dir.path())).bytes, None);
        // Without an address the model number finds it.
        other.pci.clear();
        assert_eq!(read(&other, &files(dir.path())).bytes, Some(8_573_157_376));
    }

    #[test]
    fn broken_missing_and_zero_files_are_not_known() {
        for text in ["0\n", "", "lots\n", "-1\n", "99999999999999999999999\n"] {
            let dir = tempfile::tempdir().unwrap();
            card_files(
                dir.path(),
                "card0",
                "1002:7480",
                "0000:03:00.0",
                &[("mem_info_vram_total", text)],
            );
            let m = read(&big(), &files(dir.path()));
            assert_eq!(m.bytes, None, "{text:?}");
            assert_eq!(m.counted_bytes(), 4 * GB);
        }
        // Bytes that are no text, no size file, no card, no folder.
        let dir = tempfile::tempdir().unwrap();
        card_files(dir.path(), "card0", "1002:7480", "0000:03:00.0", &[]);
        assert_eq!(read(&big(), &files(dir.path())).bytes, None);
        let size = dir.path().join("card0/device/mem_info_vram_total");
        std::fs::write(size, [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(read(&big(), &files(dir.path())).bytes, None);
        let gone = dir.path().join("gone");
        assert_eq!(read(&big(), &files(&gone)).bytes, None);
        assert_eq!(read(&big(), &[]).bytes, None);
    }

    #[test]
    fn a_broken_uevent_is_no_card() {
        assert_eq!(pci_of(""), None);
        assert_eq!(pci_of("PCI_ID=1002\nPCI_SLOT_NAME=0000:03:00.0\n"), None);
        assert_eq!(pci_of("PCI_ID=10x2:7480\nPCI_SLOT_NAME=a\n"), None);
        assert_eq!(pci_of("PCI_ID=1002:7480\n"), None);
    }

    /// Another maker's card has no size file: the next reader is asked, for
    /// the drawing adapter itself.
    #[test]
    fn the_next_reader_answers_where_the_first_has_no_size() {
        let dir = tempfile::tempdir().unwrap();
        card_files(dir.path(), "card0", "10DE:2684", "0000:01:00.0", &[]);
        let a = adapter(
            "Other",
            "0000:01:00.0",
            (0x10de, 0x2684),
            DeviceType::DiscreteGpu,
        );
        let mut readers = files(dir.path());
        readers.push(Box::new(Fixed(
            "the driver",
            vec![Card {
                which: Which::Drawing,
                own: Some(24 * GB),
                shared: Some(32 * GB),
            }],
        )));
        let m = read(&a, &readers);
        assert_eq!((m.bytes, m.source.as_str()), (Some(24 * GB), "the driver"));
    }

    #[test]
    fn cards_without_an_address_are_found_by_their_model() {
        // As DXGI lists them.
        let list = [card(SMALL, GB / 2, 8 * GB), card(BIG, 8 * GB, 8 * GB)];
        assert_eq!(memory_of(&big(), &list), Some(8 * GB));
        assert_eq!(memory_of(&small(), &list), Some(8 * GB + GB / 2));
        assert_eq!(memory_of(&small(), &list[..1]), Some(8 * GB + GB / 2));
        assert_eq!(memory_of(&big(), &list[..1]), None);
        assert_eq!(memory_of(&big(), &[]), None);
        assert_eq!(memory_of(&big(), &[card(BIG, 0, 8 * GB)]), None);
        // One model twice: the smaller, and never one without a size.
        let twins = [card(BIG, 0, 0), card(BIG, 16 * GB, 0), card(BIG, 8 * GB, 0)];
        assert_eq!(memory_of(&big(), &twins), Some(8 * GB));
        // Nonsense sizes do not overflow.
        let huge = [card(SMALL, u64::MAX, u64::MAX)];
        assert_eq!(memory_of(&small(), &huge), Some(u64::MAX));
    }

    #[test]
    fn software_drawing_has_no_card() {
        let a = adapter("llvmpipe", "", (0x10005, 0), DeviceType::Cpu);
        let all = Fixed(
            "x",
            vec![Card {
                which: Which::Drawing,
                own: Some(32 * GB),
                shared: None,
            }],
        );
        let m = read(&a, &[Box::new(all)]);
        assert_eq!((m.bytes, m.kind), (None, None));
        assert!(m.line().contains("no graphics card"), "{}", m.line());
    }

    #[test]
    fn the_adapter_is_the_renderers() {
        let mut i = wgpu::AdapterInfo::new(DeviceType::DiscreteGpu, wgpu::Backend::Vulkan);
        i.name = "Big".into();
        (i.vendor, i.device) = BIG;
        i.device_pci_bus_id = "0000:03:00.0".into();
        assert_eq!(Adapter::from(&i), big());
    }

    /// Answers when told to; panics instead when the sender is gone.
    struct Slow(Receiver<Vec<Card>>);
    impl CardReader for Slow {
        fn source(&self) -> &'static str {
            "a slow system"
        }
        fn cards(&self) -> Vec<Card> {
            self.0.recv().expect("the made-up reader breaks")
        }
    }

    fn app_with(reader: Slow) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, GraphicsMemoryPlugin));
        app.insert_resource(Reading::start(big(), vec![Box::new(reader)]));
        app
    }

    fn update_until_answered(app: &mut App) {
        for _ in 0..2000 {
            app.update();
            if !app.world().contains_resource::<Reading>() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no answer in 10 s");
    }

    #[test]
    fn frames_do_not_wait_and_the_console_shows_the_answer() {
        let (tx, rx) = channel();
        let mut app = app_with(Slow(rx));
        for _ in 0..5 {
            app.update();
        }
        assert!(app.world().contains_resource::<Reading>());
        tx.send(vec![card(BIG, 8 * GB, 0)]).unwrap();
        update_until_answered(&mut app);
        let text = ocw_ui::quality::gpu_text(app.world());
        assert!(
            text.contains("graphics memory: Big, 8192 MB, dedicated, from a slow system"),
            "{text}"
        );
    }

    #[test]
    fn a_reader_that_panics_counts_as_4_gb() {
        let (tx, rx) = channel();
        drop(tx);
        let mut app = app_with(Slow(rx));
        update_until_answered(&mut app);
        let card = &app.world().resource::<GraphicsCard>().0;
        assert_eq!(card.counted_bytes(), 4 * GB);
        assert!(card.line().contains("reading it failed"), "{}", card.line());
    }

    #[test]
    fn without_a_renderer_nothing_is_read_or_shown() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, GraphicsMemoryPlugin));
        app.update();
        assert!(!app.world().contains_resource::<GraphicsCard>());
        assert!(!ocw_ui::quality::gpu_text(app.world()).contains("graphics memory"));
    }

    /// The computer's real cards, each reader's number beside the other –
    /// to compare with the system's own tools.
    #[test]
    #[ignore = "reads the real graphics cards: run by hand with --ignored --nocapture"]
    fn this_computers_cards() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapters = bevy::tasks::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY));
        for a in adapters {
            let info = a.get_info();
            let a = RenderAdapter::new(a);
            println!(
                "{:?} {:?} pci '{}' {:04x}:{:04x}",
                info.backend, info.device_type, info.device_pci_bus_id, info.vendor, info.device
            );
            let from = std::time::Instant::now();
            let m = read(&(&info).into(), &system::readers(a.clone()));
            println!("  {} ({:?}, {:?} bytes)", m.line(), from.elapsed(), m.bytes);
            for r in system::readers(a) {
                println!(
                    "  {}: {:?} bytes",
                    r.source(),
                    memory_of(&(&info).into(), &r.cards())
                );
            }
        }
    }
}
