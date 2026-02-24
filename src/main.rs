use std::{sync::LazyLock, thread::available_parallelism};

use anyhow::{Result, anyhow};
use api_req::{ApiCaller, Method, Payload, header};
use clap::Parser;
use dotenv::dotenv;
use futures::StreamExt;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use serde::{Deserialize, Serialize};
use tokio::{fs, io::AsyncWriteExt};
use url::Url;

#[cfg(feature = "gif")]
use core::slice;
#[cfg(feature = "gif")]
use std::{
    ffi::CString,
    io::{BufReader, Read as _},
    path::{Path, PathBuf},
};

#[cfg(feature = "gif")]
use rsmpeg::{
    avcodec::{AVCodec, AVCodecContext, AVPacket},
    avformat::AVFormatContextOutput,
    avutil::{AVFrame, ra},
    error::RsmpegError,
    ffi::{
        AV_CODEC_ID_H264, AV_CODEC_ID_MJPEG, AV_PIX_FMT_YUV420P, AV_PIX_FMT_YUVJ444P,
        AV_TIME_BASE_Q, SWS_BICUBIC, av_log_set_callback, av_new_packet,
    },
    swscale::SwsContext,
};
#[cfg(feature = "gif")]
use zip::ZipArchive;

#[cfg(feature = "gif")]
const PIXIV_GIF_TIME_BASE: i32 = 600;

static PROGRESS_BARS: LazyLock<MultiProgress> = LazyLock::new(MultiProgress::new);

#[derive(Debug, Parser)]
#[clap(version)]
struct Cli {
    /// the times to repeat when converting into videos if it's gif
    #[cfg(feature = "gif")]
    #[arg(short, long, default_value_t = 1)]
    repeat: usize,
    /// the ids to be downloaded
    ids: Vec<isize>,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenv().ok();

    let Cli {
        #[cfg(feature = "gif")]
        repeat,
        ids,
    } = Cli::parse();

    #[cfg(feature = "gif")]
    unsafe {
        av_log_set_callback(None);
    }

    let bar = PROGRESS_BARS.add(
        ProgressBar::new(ids.len() as u64)
            .with_prefix("Total")
            .with_style(
                ProgressStyle::default_bar()
                    .template("{spinner} {prefix:10} {wide_bar:.green} {pos:>4}/{len:>4}")
                    .unwrap()
                    .progress_chars("## "),
            ),
    );

    let mut tasks = futures::stream::iter(ids)
        .map(|id| async move {
            download(
                id,
                #[cfg(feature = "gif")]
                repeat,
            )
            .await?;
            Ok::<_, anyhow::Error>(())
        })
        .buffer_unordered(available_parallelism().map(|num| num.get()).unwrap_or(8));

    while let Some(res) = tasks.next().await {
        bar.inc(1);
        if let Err(e) = res {
            bar.abandon_with_message(e.to_string());
        }
    }
    bar.finish();

    Ok(())
}

#[derive(Debug, ApiCaller)]
#[api_req(
    base_url = "https://www.pixiv.net",
    default_headers = [
        (header::USER_AGENT, "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.2 Safari/605.1.15"),
        (header::REFERER, "https://www.pixiv.net"),
    ],
    default_headers_env_or_omit = [
        (header::COOKIE, "PIXIV_COOKIE"),
    ]
)]
struct PixivApi;

#[derive(Debug, Serialize, Payload)]
#[api_req(
    path = "/ajax/illust/{id}",
    method = Method::GET,
    headers = [
        (header::REFERER, "https://www.pixiv.net/artworks/{id}"),
    ]
)]
struct IllustDetailReq {
    #[serde(skip)]
    id: isize,
}

#[derive(Debug, Deserialize)]
struct IllustDetailResp {
    body: IllustDetailRespBody,
}

#[derive(Debug, Deserialize)]
struct IllustDetailRespBody {
    #[serde(rename = "illustType")]
    illust_type: u8,
    #[cfg(feature = "gif")]
    height: i32,
    #[cfg(feature = "gif")]
    width: i32,
}

#[derive(Debug, Serialize, Payload)]
#[api_req(
    path = "/ajax/illust/{id}/pages",
    method = Method::GET,
    headers = [
        (header::REFERER, "https://www.pixiv.net/artworks/{id}"),
    ]
)]
struct IllustPageReq {
    #[serde(skip)]
    id: isize,
}

#[derive(Debug, Deserialize)]
struct IllustPageResp {
    #[serde(rename = "body")]
    illusts: Vec<Illust>,
}

#[derive(Debug, Deserialize)]
struct Illust {
    urls: IllustUrls,
}

#[derive(Debug, Deserialize)]
struct IllustUrls {
    original: Url,
}

#[cfg(feature = "gif")]
#[derive(Debug, Serialize, Payload)]
#[api_req(
    path = "/ajax/illust/{id}/ugoira_meta",
    method = Method::GET,
    headers = [
        (header::REFERER, "https://www.pixiv.net/artworks/{id}"),
    ]
)]
struct UgoiraMetaReq {
    #[serde(skip)]
    id: isize,
}

#[cfg(feature = "gif")]
#[derive(Debug, Deserialize)]
struct UgoiraMetaResp {
    body: UgoiraMetaRespBody,
}

#[cfg(feature = "gif")]
#[derive(Debug, Deserialize)]
struct UgoiraMetaRespBody {
    src: Url,
    #[serde(rename = "originalSrc")]
    src_original: Option<Url>,
    frames: Vec<UgoiraMetaRespFrame>,
}

#[cfg(feature = "gif")]
#[derive(Debug, Deserialize)]
struct UgoiraMetaRespFrame {
    file: String,
    delay: i64,
}

async fn download(id: isize, #[cfg(feature = "gif")] repeat: usize) -> Result<()> {
    let payload = IllustDetailReq { id };
    let resp: IllustDetailResp = PixivApi::request(payload).await?;

    match resp.body.illust_type {
        0 => download_illusts(id).await?,
        #[cfg(feature = "gif")]
        2 => download_ugoira(id, resp.body.width, resp.body.height, repeat).await?,
        t => eprintln!("unimplemented illust type {t}"),
    }

    Ok(())
}

async fn download_illusts(id: isize) -> Result<()> {
    let payload = IllustPageReq { id };
    let resp: IllustPageResp = PixivApi::request(payload).await?;

    let bar = PROGRESS_BARS.add(
        ProgressBar::new(resp.illusts.len() as u64)
            .with_prefix(format!("{}", id))
            .with_style(
                ProgressStyle::default_bar()
                    .template("{spinner} {prefix:10} {wide_bar} {pos:>4}/{len:>4}")
                    .unwrap()
                    .progress_chars("## "),
            ),
    );

    let mut tasks = futures::stream::iter(resp.illusts)
        .map(|illust| download_illust(illust.urls))
        .buffer_unordered(available_parallelism().map(|num| num.get()).unwrap_or(8));
    while let Some(res) = tasks.next().await {
        if let Err(e) = res {
            bar.println(e.to_string());
        }
        bar.inc(1);
    }

    bar.finish();
    Ok(())
}

async fn download_illust(urls: IllustUrls) -> Result<()> {
    let url = urls.original;

    let file_name = url.path_segments().unwrap().next_back().unwrap();
    let mut resp = PixivApi::client().get(url.as_ref()).send().await?;

    if resp.status() != 200 {
        return Err(anyhow!("Failed with status code: {}", resp.status()));
    }

    let bar = if let Some(len) = resp.content_length() {
        PROGRESS_BARS.add(
            ProgressBar::new(len)
                .with_prefix(file_name.to_string())
                .with_style(
                    ProgressStyle::default_bar()
                        .template(
                            "{spinner:.green} [{elapsed_precise}] [{wide_bar:.cyan/blue}] {bytes:>10}/{total_bytes:>10} ({eta:^5})",
                        )
                        .unwrap()
                        .progress_chars("## "),
                ),
        )
    } else {
        PROGRESS_BARS.add(ProgressBar::no_length())
    };

    let mut f = fs::File::create(file_name).await?;
    while let Some(chunk) = resp.chunk().await? {
        f.write_all(&chunk).await?;
        bar.inc(chunk.len() as u64);
    }
    f.flush().await?;

    bar.finish();

    Ok(())
}

#[cfg(feature = "gif")]
async fn download_ugoira(id: isize, width: i32, height: i32, repeat: usize) -> Result<()> {
    let payload = UgoiraMetaReq { id };
    let resp: UgoiraMetaResp = PixivApi::request(payload).await?;

    let url = if let Some(url) = resp.body.src_original {
        url
    } else {
        resp.body.src
    };
    let frames = resp.body.frames;

    let file_name = PathBuf::from(url.path_segments().unwrap().next_back().unwrap());
    let mut resp = PixivApi::client().get(url.as_ref()).send().await?;

    if resp.status() != 200 {
        return Err(anyhow!("Failed with status code: {}", resp.status()));
    }

    let bar = if let Some(len) = resp.content_length() {
        PROGRESS_BARS.add(ProgressBar::new(len)
            .with_prefix(file_name.to_string_lossy().to_string())
            .with_style(
                ProgressStyle::default_bar()
                    .template(
                        "{spinner:.green} [{elapsed_precise}] [{wide_bar:.cyan/blue}] {bytes:>10}/{total_bytes:>10} ({eta:^5})",
                    )
                    .unwrap()
                    .progress_chars("## "),
            ),)
    } else {
        PROGRESS_BARS.add(ProgressBar::no_length())
    };

    let mut f = fs::File::create(&file_name).await?;
    while let Some(chunk) = resp.chunk().await? {
        f.write_all(&chunk).await?;
        bar.inc(chunk.len() as u64);
    }
    f.flush().await?;

    bar.finish();

    tokio::task::spawn_blocking({
        let file_name = file_name.clone();
        move || merge_ugoira(file_name, frames, width, height, repeat)
    })
    .await??;

    fs::remove_file(file_name).await?;

    Ok(())
}

#[cfg(feature = "gif")]
fn merge_ugoira(
    zip_file: impl AsRef<Path>,
    delays: Vec<UgoiraMetaRespFrame>,
    width: i32,
    height: i32,
    repeat: usize,
) -> Result<()> {
    let mut ofmt_ctx = AVFormatContextOutput::create(
        CString::new(zip_file.as_ref().with_extension("mp4").to_str().unwrap())
            .unwrap()
            .as_c_str(),
    )?;

    let decoder = AVCodec::find_decoder(AV_CODEC_ID_MJPEG).unwrap();
    let mut decoder = AVCodecContext::new(&decoder);
    decoder.set_width(width);
    decoder.set_height(height);
    decoder.set_pix_fmt(AV_PIX_FMT_YUVJ444P);
    decoder.open(None)?;

    let mut sws_scaler = SwsContext::get_context(
        width,
        height,
        decoder.pix_fmt,
        width,
        height,
        AV_PIX_FMT_YUV420P,
        SWS_BICUBIC,
        None,
        None,
        None,
    )
    .unwrap();

    let encoder = AVCodec::find_encoder(AV_CODEC_ID_H264).unwrap();
    let mut encoder = AVCodecContext::new(&encoder);
    encoder.set_width(width);
    encoder.set_height(height);
    encoder.set_framerate(ra(60, 1));
    encoder.set_time_base(AV_TIME_BASE_Q);
    encoder.set_pix_fmt(AV_PIX_FMT_YUV420P);
    encoder.open(None)?;

    let stream_index = {
        let mut stream = ofmt_ctx.new_stream();
        stream.set_codecpar(encoder.extract_codecpar());
        stream.set_time_base(AV_TIME_BASE_Q);
        stream.index
    };
    ofmt_ctx.write_header(&mut None)?;

    let mut v_frame = AVFrame::new();
    v_frame.set_width(width);
    v_frame.set_height(height);
    v_frame.set_format(AV_PIX_FMT_YUV420P);
    v_frame.set_pts(0);
    v_frame.alloc_buffer()?;

    let mut packet = AVPacket::new();
    unsafe {
        if av_new_packet(packet.as_mut_ptr(), 10 * 1024 * 1024) != 0 {
            return Err(anyhow!("Failed to allocate packet buffer"));
        }
    }

    let mut za = ZipArchive::new(BufReader::new(std::fs::File::open(zip_file)?))?;
    let bar = PROGRESS_BARS.add(
        ProgressBar::new((delays.len() * repeat) as u64)
            .with_prefix("Muxing")
            .with_style(
                ProgressStyle::default_bar()
                    .template("{spinner} {prefix:10} {wide_bar} {pos:>4}/{len:>4}")
                    .unwrap()
                    .progress_chars("## "),
            ),
    );

    for UgoiraMetaRespFrame { file, delay } in delays.iter().collect::<Vec<_>>().repeat(repeat) {
        let mut file = BufReader::new(za.by_name(file)?);

        unsafe {
            let mut buf =
                slice::from_raw_parts_mut((*packet.as_mut_ptr()).data, packet.size as usize);
            loop {
                let size = file.read(buf)?;
                if size == 0 {
                    break;
                }
                buf = &mut buf[size..];
            }
            buf.fill(0); // clear unused space
        }

        decoder.send_packet(Some(&packet))?;

        loop {
            let frame = match decoder.receive_frame() {
                Err(RsmpegError::DecoderDrainError | RsmpegError::DecoderFlushedError) => break,
                res => res?,
            };
            sws_scaler.scale_frame(&frame, 0, height, &mut v_frame)?;

            encoder.send_frame(Some(&v_frame))?;

            loop {
                let mut packet = match encoder.receive_packet() {
                    Err(RsmpegError::EncoderDrainError | RsmpegError::EncoderFlushedError) => break,
                    res => res?,
                };
                packet.set_stream_index(stream_index);
                packet.rescale_ts(
                    ra(1, PIXIV_GIF_TIME_BASE),
                    ofmt_ctx.streams()[stream_index as usize].time_base,
                );

                ofmt_ctx.interleaved_write_frame(&mut packet)?;
            }
        }

        v_frame.set_pts(v_frame.pts + delay);
        bar.inc(1);
    }
    bar.finish();

    encoder.send_frame(None)?;
    loop {
        let mut packet = match encoder.receive_packet() {
            Err(RsmpegError::EncoderDrainError | RsmpegError::EncoderFlushedError) => break,
            res => res?,
        };
        packet.set_stream_index(stream_index);
        packet.rescale_ts(
            ra(1, PIXIV_GIF_TIME_BASE),
            ofmt_ctx.streams()[stream_index as usize].time_base,
        );

        ofmt_ctx.interleaved_write_frame(&mut packet)?;
    }

    ofmt_ctx.write_trailer()?;
    Ok(())
}
