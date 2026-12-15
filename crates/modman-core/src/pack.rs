//! Building packages from a folder. Output is a plain zip laid out the OMM way
//! (`<identity>/...` + `modpack.xml`), so OMM, JSGME-style tools and this manager all read it.

use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipFileBuilder};

use crate::package::DEF_FILE;
use crate::progress::Progress;
use crate::textfmt::{b64_encode, xml_escape};
use crate::util;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Compression {
    /// No compression: fastest to build and install, largest file.
    Store,
    Deflate(i64),
    /// Zstandard (zip method 93), the OMM default. Fast to decompress.
    Zstd(i64),
}

impl Compression {
    fn method(self) -> (CompressionMethod, Option<i64>) {
        match self {
            Compression::Store => (CompressionMethod::Stored, None),
            Compression::Deflate(l) => (CompressionMethod::Deflated, Some(l.clamp(1, 9))),
            Compression::Zstd(l) => (CompressionMethod::Zstd, Some(l.clamp(1, 22))),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PackMeta {
    /// Package identity, e.g. `My_Mod_v1.0`; becomes the file name and the root folder.
    pub identity: String,
    pub description: String,
    pub category: String,
    pub dependencies: Vec<String>,
    /// PNG or JPEG shown in the manager.
    pub thumbnail: Option<PathBuf>,
}

/// Formats that do not compress further; they are stored to save time.
const INCOMPRESSIBLE: [&str; 14] = ["zip", "7z", "rar", "ozp", "jpg", "jpeg", "png", "ogg", "mp3", "mp4", "webm", "gz", "xz", "zst"];
/// Files up to this size are compressed in parallel in memory; bigger ones are streamed.
const PARALLEL_LIMIT: u64 = 64 * 1024 * 1024;
/// Memory budget for one parallel batch.
const BATCH_BYTES: u64 = 512 * 1024 * 1024;

pub fn modpack_xml(meta: &PackMeta, root: &str) -> Result<String> {
    let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<modpack>\n");
    x += &format!("  <install>{}</install>\n", xml_escape(root));
    if !meta.category.is_empty() {
        x += &format!("  <category>{}</category>\n", xml_escape(&meta.category));
    }
    if !meta.dependencies.is_empty() {
        x += "  <dependencies>\n";
        for d in &meta.dependencies {
            x += &format!("    <ident>{}</ident>\n", xml_escape(d));
        }
        x += "  </dependencies>\n";
    }
    if !meta.description.is_empty() {
        x += &format!("  <description>{}</description>\n", xml_escape(&meta.description.replace('\n', "\r\n")));
    }
    if let Some(t) = &meta.thumbnail {
        let data = fs::read(t).with_context(|| format!("reading thumbnail {}", t.display()))?;
        let mime = if data.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png" } else { "image/jpeg" };
        x += &format!("  <thumbnail>data:{mime};base64,{}</thumbnail>\n", b64_encode(&data));
    }
    x += "</modpack>\n";
    Ok(x)
}

/// Build `out` from the files in `src_dir` (whose tree mirrors the target folder).
pub fn create_package(src_dir: &Path, out: &Path, meta: &PackMeta, comp: Compression, progress: &Progress) -> Result<()> {
    if meta.identity.trim().is_empty() {
        bail!("package identity is empty");
    }
    let files = util::walk_files(src_dir, false)?;
    if files.is_empty() {
        bail!("{} has no files", src_dir.display());
    }
    let root = util::safe_name(&meta.identity);
    let total: u64 = files.iter().map(|f| f.size).sum();
    progress.begin(format!("Packing {}", meta.identity), total);

    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = out.with_extension("part");
    let result = (|| -> Result<()> {
        let mut zip = zip::ZipWriter::new(BufWriter::with_capacity(util::COPY_BUF, File::create(&tmp)?));
        let (method, level) = comp.method();
        let opts_for = |rel: &str, size: u64| -> SimpleFileOptions {
            let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            let (m, l) = if INCOMPRESSIBLE.contains(&ext.as_str()) { (CompressionMethod::Stored, None) } else { (method, level) };
            SimpleFileOptions::default().compression_method(m).compression_level(l).large_file(size >= 0xFFFF_0000)
        };

        let def = modpack_xml(meta, &root)?;
        zip.start_file(DEF_FILE, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated))?;
        zip.write_all(def.as_bytes())?;

        // Small files: compress in parallel batches, append in order.
        let mut i = 0;
        while i < files.len() {
            if progress.is_cancelled() {
                bail!("cancelled");
            }
            if files[i].size > PARALLEL_LIMIT {
                let f = &files[i];
                let name = format!("{root}/{}", f.rel);
                zip.start_file(name, opts_for(&f.rel, f.size))?;
                let mut r = BufReader::with_capacity(util::COPY_BUF, File::open(&f.path)?);
                let mut buf = vec![0u8; util::COPY_BUF];
                loop {
                    if progress.is_cancelled() {
                        bail!("cancelled");
                    }
                    let n = r.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    zip.write_all(&buf[..n])?;
                    progress.add(n as u64);
                }
                i += 1;
                continue;
            }
            let mut j = i;
            let mut bytes = 0;
            while j < files.len() && files[j].size <= PARALLEL_LIMIT && bytes < BATCH_BYTES {
                bytes += files[j].size;
                j += 1;
            }
            let prepared: Vec<Result<zip::write::PreparedZipFile>> = files[i..j]
                .par_iter()
                .map(|f| {
                    let mut b = ZipFileBuilder::new(format!("{root}/{}", f.rel), opts_for(&f.rel, f.size))?;
                    let data = fs::read(&f.path).with_context(|| format!("reading {}", f.path.display()))?;
                    b.write_all(&data)?;
                    progress.add(f.size);
                    Ok(b.finish()?)
                })
                .collect();
            for p in prepared {
                zip.add_prepared_file(p?)?;
            }
            i = j;
        }
        let mut w = zip.finish()?;
        w.flush()?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            if out.exists() {
                fs::remove_file(out)?;
            }
            fs::rename(&tmp, out)?;
            progress.log(format!("Created {} ({})", out.display(), util::human_size(fs::metadata(out)?.len())));
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}
