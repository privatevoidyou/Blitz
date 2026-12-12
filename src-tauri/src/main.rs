// 正式版隐藏 Windows 控制台黑框
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// 入口：默认启动界面；带 --worker / --ops-worker <req> <res> <blake3_sha> 参数时作为一次性提权执行进程（不创建窗口）
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 5 && args[1] == "--worker" {
        cleaner_lib::job_worker(&args[2], &args[3], &args[4], args.get(5).map(|s| s.as_str()));
        return;
    }
    if args.len() >= 5 && args[1] == "--ops-worker" {
        cleaner_lib::ops_worker(&args[2], &args[3], &args[4]);
        return;
    }
    cleaner_lib::run();
}
