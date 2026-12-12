// 正式版隐藏 Windows 控制台黑框
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// 入口：正式版已自带管理员清单无需外部 worker；debug 模式下支持 --worker / --ops-worker 一次性提权测试入口
fn main() {
    #[cfg(debug_assertions)]
    {
        let args: Vec<String> = std::env::args().collect();
        if args.len() >= 5 && args[1] == "--worker" {
            cleaner_lib::job_worker(&args[2], &args[3], &args[4], args.get(5).map(|s| s.as_str()));
            return;
        }
        if args.len() >= 5 && args[1] == "--ops-worker" {
            cleaner_lib::ops_worker(&args[2], &args[3], &args[4]);
            return;
        }
    }
    cleaner_lib::run();
}
