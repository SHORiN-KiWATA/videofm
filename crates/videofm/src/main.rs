mod cli;
#[cfg(target_os = "linux")]
mod mpris;
mod paths;
mod service;
#[cfg(target_os = "linux")]
mod tray;

use std::process::ExitCode;

/// glibc 默认给每个线程单独留内存，用完也不还给系统，放久了会越占越多。
#[cfg(target_env = "gnu")]
fn limit_memory() {
    // SAFETY: 还没有别的线程，参数也都是文档写明的。
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 256 * 1024);
    }
}

fn main() -> ExitCode {
    #[cfg(target_env = "gnu")]
    limit_memory();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    match cli::run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(cli::Failure::Usage(message)) => {
            eprintln!("{message}\n执行 videofm help 查看用法");
            ExitCode::from(2)
        }
        Err(cli::Failure::Failed(message)) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
