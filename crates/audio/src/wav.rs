use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

pub struct WavWriter {
    writer: BufWriter<File>,
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    is_float: bool,
    data_bytes: u32,
}

impl WavWriter {
    /// Create a new 16-bit PCM or 32-bit float WAV file.
    pub fn create<P: AsRef<Path>>(
        path: P,
        sample_rate: u32,
        channels: u16,
        is_float: bool,
    ) -> std::io::Result<Self> {
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);

        let bits_per_sample = if is_float { 32 } else { 16 };
        let block_align = channels * (bits_per_sample / 8);
        let byte_rate = sample_rate * block_align as u32;
        let format_tag: u16 = if is_float { 3 } else { 1 };

        // Write placeholder 44-byte RIFF/WAVE header
        writer.write_all(b"RIFF")?;
        writer.write_all(&0u32.to_le_bytes())?; // placeholder for total size
        writer.write_all(b"WAVE")?;

        // "fmt " chunk
        writer.write_all(b"fmt ")?;
        writer.write_all(&16u32.to_le_bytes())?; // subchunk1 size (16 for PCM/IEEE float basic)
        writer.write_all(&format_tag.to_le_bytes())?;
        writer.write_all(&channels.to_le_bytes())?;
        writer.write_all(&sample_rate.to_le_bytes())?;
        writer.write_all(&byte_rate.to_le_bytes())?;
        writer.write_all(&block_align.to_le_bytes())?;
        writer.write_all(&bits_per_sample.to_le_bytes())?;

        // "data" chunk
        writer.write_all(b"data")?;
        writer.write_all(&0u32.to_le_bytes())?; // placeholder for data size

        Ok(Self {
            writer,
            sample_rate,
            channels,
            bits_per_sample,
            is_float,
            data_bytes: 0,
        })
    }

    /// Write interleaved f32 samples to WAV.
    pub fn write_samples(&mut self, samples: &[f32]) -> std::io::Result<()> {
        if self.is_float {
            for &s in samples {
                self.writer.write_all(&s.to_le_bytes())?;
                self.data_bytes += 4;
            }
        } else {
            for &s in samples {
                let clamped = s.clamp(-1.0, 1.0);
                let pcm16 = (clamped * 32767.0) as i16;
                self.writer.write_all(&pcm16.to_le_bytes())?;
                self.data_bytes += 2;
            }
        }
        Ok(())
    }

    /// Finalize header with exact byte counts.
    pub fn finalize(mut self) -> std::io::Result<u32> {
        self.writer.flush()?;
        let total_file_size = 36 + self.data_bytes;

        // Update RIFF total size
        self.writer.seek(SeekFrom::Start(4))?;
        self.writer.write_all(&total_file_size.to_le_bytes())?;

        // Update data chunk size
        self.writer.seek(SeekFrom::Start(40))?;
        self.writer.write_all(&self.data_bytes.to_le_bytes())?;

        self.writer.flush()?;
        Ok(self.data_bytes)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn bits_per_sample(&self) -> u16 {
        self.bits_per_sample
    }

    pub fn data_bytes(&self) -> u32 {
        self.data_bytes
    }
}
