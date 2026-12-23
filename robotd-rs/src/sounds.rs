use crate::{audio::sound_dir, pb};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};
use tonic::Status;

const CHUNK: usize = 32 * 1024;
const LIMIT: u32 = 32 * 1024 * 1024;

pub struct Upload {
    id: String,
    path: PathBuf,
    file: File,
    name: String,
}
impl Drop for Upload {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn path(name: &str) -> Result<PathBuf, Status> {
    if name.trim().is_empty()
        || name.trim() != name
        || name.starts_with('.')
        || name.len() > 200
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err(Status::invalid_argument("请使用不带路径的音频名"));
    }
    let path = sound_dir().join(format!("{name}.wav"));
    if path.is_symlink() || (path.exists() && !path.is_file()) {
        return Err(Status::invalid_argument("只允许普通 WAV 文件"));
    }
    Ok(path)
}

fn io(e: std::io::Error) -> Status {
    match e.kind() {
        std::io::ErrorKind::AlreadyExists => Status::already_exists("已存在同名音频"),
        std::io::ErrorKind::NotFound => Status::not_found("音频或音库目录不存在"),
        _ => Status::unavailable(e.to_string()),
    }
}

pub fn manage(
    slot: &mut Option<Upload>,
    r: pb::SoundFileRequest,
) -> Result<pb::SoundChunk, Status> {
    let target = path(&r.name)?;
    let mut result = pb::SoundChunk::default();
    match r.op.as_str() {
        "delete" => fs::remove_file(target).map_err(io)?,
        "rename" => {
            let dest = path(&r.new_name)?;
            // 硬链接不会像 rename 那样静默覆盖同名文件。
            fs::hard_link(&target, &dest).map_err(io)?;
            if let Err(e) = fs::remove_file(target) {
                let _ = fs::remove_file(dest);
                return Err(io(e));
            }
        }
        "read" => {
            let mut f = File::open(target).map_err(io)?;
            result.size = f
                .metadata()
                .map_err(io)?
                .len()
                .try_into()
                .map_err(|_| Status::out_of_range("文件过大"))?;
            f.seek(SeekFrom::Start(r.offset.into())).map_err(io)?;
            result.data.resize(
                (result.size.saturating_sub(r.offset) as usize).min(CHUNK),
                0,
            );
            f.read_exact(&mut result.data).map_err(io)?;
        }
        "upload" => {
            if r.data.is_empty()
                || r.data.len() > CHUNK
                || r.offset > LIMIT - r.data.len() as u32
                || r.upload_id.is_empty()
            {
                return Err(Status::invalid_argument("上传分片无效或音频超过 32 MiB"));
            }
            if r.offset == 0 {
                if target.exists() {
                    return Err(Status::already_exists("已存在同名音频"));
                }
                let tmp = sound_dir().join(format!(".{}.part", uuid::Uuid::new_v4()));
                *slot = Some(Upload {
                    id: r.upload_id.clone(),
                    file: File::create_new(&tmp).map_err(io)?,
                    path: tmp,
                    name: r.name.clone(),
                });
            }
            let upload = slot
                .as_mut()
                .filter(|u| u.id == r.upload_id && u.name == r.name)
                .ok_or_else(|| Status::aborted("上传已失效"))?;
            if upload.file.stream_position().map_err(io)? != u64::from(r.offset) {
                return Err(Status::aborted("上传分片顺序错误"));
            }
            upload.file.write_all(&r.data).map_err(io)?;
            result.size = r.offset + r.data.len() as u32;
            if r.last {
                let upload = slot.take().unwrap();
                let mut wav = hound::WavReader::open(&upload.path)
                    .map_err(|_| Status::invalid_argument("无效 WAV 文件"))?;
                let spec = wav.spec();
                if ![1, 2].contains(&spec.channels)
                    || spec.bits_per_sample != 16
                    || spec.sample_format != hound::SampleFormat::Int
                    || ![
                        8000, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000, 192000,
                    ]
                    .contains(&spec.sample_rate)
                    || wav.duration() < spec.sample_rate / 1000
                    || wav.seek(wav.duration() - 1).is_err()
                    || !matches!(
                        wav.samples::<i16>().nth(spec.channels as usize - 1),
                        Some(Ok(_))
                    )
                {
                    return Err(Status::invalid_argument(
                        "需要完整的单声道或双声道 PCM16 WAV",
                    ));
                }
                fs::hard_link(&upload.path, target).map_err(io)?;
            }
        }
        _ => return Err(Status::invalid_argument("未知音库操作")),
    }
    Ok(result)
}
