@echo off
rem 开发启动脚本：某些环境下 WebView2 的 renderer 进程会被沙箱拦截，窗口表现为纯白。
rem 加上 --no-sandbox 即可正常渲染（不需要 --disable-gpu，保留 GPU 加速以保证动画流畅）。
set WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox
npm run tauri dev
