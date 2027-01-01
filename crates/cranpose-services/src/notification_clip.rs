//! Short notification audio lives outside temporary media and share caches.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::PathBuf,
};

/// A stable local alert sound. Use a distinct key for each immutable recording
/// and account. Only a digest of the key appears in system settings or paths.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NotificationClip(String);

impl NotificationClip {
    /// Make the same handle after a restart. No disk access takes place here.
    #[must_use]
    pub fn new(key: &str) -> Self {
        Self(format!(
            "cranpose_{}.wav",
            crate::sha256_hex(key.as_bytes())
        ))
    }

    /// A path-free basename for the host notification API.
    #[must_use]
    pub fn file_name(&self) -> &str {
        &self.0
    }

    pub(crate) fn path(&self) -> Option<PathBuf> {
        Some(crate::default_notifier().sound_directory()?.join(&self.0))
    }

    /// Check persistent storage on the IO dispatcher. Unsupported hosts return
    /// [`io::ErrorKind::Unsupported`] so the caller can skip a network transfer.
    pub fn is_installed(&self) -> io::Result<bool> {
        self.destination()?.try_exists()
    }

    fn destination(&self) -> io::Result<PathBuf> {
        self.path()
            .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))
    }

    /// Delete an app-installed clip on the IO dispatcher. Removal is idempotent.
    pub fn remove(&self) -> io::Result<()> {
        match fs::remove_file(self.destination()?) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// Install signed, interleaved PCM as a short WAVE file. Call on a worker.
    /// A reader sees the old file or the entire new one after publication.
    /// [Apple notification sounds](https://developer.apple.com/library/archive/documentation/NetworkingInternet/Conceptual/RemoteNotificationsPG/SupportingNotificationsinYourApp.html)
    /// must be shorter than thirty seconds.
    pub fn install_pcm(
        &self,
        sample_rate: u32,
        channels: u16,
        samples: impl Iterator<Item = f32>,
    ) -> io::Result<()> {
        let path = self.destination()?;
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(parent)?;
        let wave = wave(sample_rate, channels, samples)?;
        let mut nonce = [0; 16];
        crate::fill_random(&mut nonce)
            .map_err(|_| io::Error::other("Cannot stage notification sound"))?;
        let staged = parent.join(format!(".{}.tmp", crate::sha256_hex(&nonce)));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let written = options.open(&staged)?.write_all(&wave);
        let result = written.and_then(|()| fs::rename(&staged, path));
        if result.is_err()
            && let Err(error) = fs::remove_file(staged)
        {
            log::warn!("removing a staged notification sound failed: {error}");
        }
        result
    }
}

fn wave(rate: u32, channels: u16, samples: impl Iterator<Item = f32>) -> io::Result<Vec<u8>> {
    // Bound PCM storage even for malformed sample-rate metadata. Support up to
    // 192 kHz stereo with a signed 16-bit sample for each channel.
    if !(1..=192_000).contains(&rate) || !(1..=2).contains(&channels) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let block = channels * 2;
    let byte_rate = rate * u32::from(block);
    let limit = byte_rate as usize * 30;
    let mut out = Vec::from(*b"RIFF\0\0\0\0WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data\0\0\0\0");
    let header = out.len();
    for sample in samples {
        if !sample.is_finite() || out.len() - header + 2 >= limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let pcm = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }
    let data = out.len() - header;
    if data == 0 || !data.is_multiple_of(usize::from(block)) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let riff_len = u32::try_from(out.len() - 8).map_err(|_| io::ErrorKind::InvalidData)?;
    let data_len = u32::try_from(data).map_err(|_| io::ErrorKind::InvalidData)?;
    out[4..8].copy_from_slice(&riff_len.to_le_bytes());
    out[header - 4..header].copy_from_slice(&data_len.to_le_bytes());
    Ok(out)
}
