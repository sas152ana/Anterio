use std::io::Write;
use std::process::{Child, ChildStdin, Stdio};

use crate::render::ffmpeg_command;

pub struct VideoExporter {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl VideoExporter {
    pub fn new(filename: &str, width: u32, height: u32, fps: u32) -> Result<Self, String> {
        let mut cmd = ffmpeg_command()?;
        cmd.args([
            "-y",
            "-f", "rawvideo",
            "-vcodec", "rawvideo",
            "-s", &format!("{}x{}", width, height),
            "-pix_fmt", "rgb24",
            "-r", &format!("{}", fps),
            "-i", "-",
            "-c:v", "libx264",
            "-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-pix_fmt", "yuv420p",
            "-preset", "fast",
            "-crf", "18",
            filename,
        ]);
        cmd.stdin(Stdio::piped());
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }

        match cmd.spawn() {
            Ok(mut child) => {
                let stdin = child.stdin.take();
                Ok(Self {
                    child: Some(child),
                    stdin,
                })
            }
            Err(e) => Err(format!("FFmpeg launch error: {}. Make sure ffmpeg is installed.", e)),
        }
    }

    pub fn write_frame(&mut self, rgb_bytes: &[u8]) -> Result<(), String> {
        if let Some(stdin) = &mut self.stdin {
            stdin.write_all(rgb_bytes).map_err(|e| e.to_string())?;
            Ok(())
        } else {
            Err("FFmpeg stdin closed".to_string())
        }
    }

    pub fn finish(&mut self) -> Result<(), String> {
        self.stdin = None; // Closes stdin so ffmpeg finalizes
        if let Some(mut child) = self.child.take() {
            child.wait().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

impl Drop for VideoExporter {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}