use super::*;
use crate::kept_pixels_file::Head;

#[test]
fn memory_store_loads_ckp2_blob_checks_format_and_gates_snapshots() {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let len = (8 * 4 * 4) as u32;
    let mut entries = HashMap::default();
    entries.insert(
        77,
        Drawn {
            head: Head {
                key: 77,
                format: format_key(format),
                width: 8,
                height: 4,
                last: 3,
                len,
            },
            bytes: vec![0xab; len as usize],
        },
    );
    let blob = encode_blob(3, WEB_MOST_BYTES, &entries, &HashSet::default());

    let mut mem = KeptMemory::new();
    mem.load_blob(&blob);
    assert!(mem.holds(77, (8, 4), format));
    assert!(!mem.holds(77, (4, 4), format));
    assert!(!mem.holds(77, (8, 4), wgpu::TextureFormat::Bgra8Unorm));
    assert!(mem.take_snapshot().is_none());

    mem.dirty = true;
    let exported = mem.take_snapshot().expect("dirty memory exports snapshot");
    assert!(mem.take_snapshot().is_none());
    let (launch, redecoded) = decode_blob(&exported).expect("re-decode snapshot");
    assert_eq!(launch, 4);
    assert_eq!(redecoded[&77].bytes, vec![0xab; len as usize]);

    // Exercise budget trimming on oversized entries.
    mem.entries.insert(
        78,
        Drawn {
            head: Head {
                key: 78,
                format: format_key(format),
                width: 8,
                height: 4,
                last: 0,
                len: u32::try_from(WEB_MOST_BYTES).expect("budget fits u32"),
            },
            bytes: Vec::new(),
        },
    );
    mem.used.insert(77);
    mem.trim_to_budget();
    assert!(mem.entries.contains_key(&77));
    assert!(!mem.entries.contains_key(&78));
}
