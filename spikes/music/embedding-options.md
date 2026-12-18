# acestep.cpp 嵌入方式比较（M0 ⑥ Step 3）

日期：2026-12-18。acestep.cpp `dea01b4`，MIT 许可（可以静态链接，也可以随 App 分发）。

## 它提供了什么

- `libacestep-core.a`（静态库）+ ggml（Metal + Accelerate）。约 1.6 万行 C++。
- `src/pipeline-lm.h`、`src/pipeline-synth.h` 是一套 **C 风格的 C++ 接口**：普通结构体和自由函数，例如 `ace_lm_load/generate/free`、`ace_synth_load`、`ace_synth_job_run_dit`、VAE 解码、`ace_audio_free`。有以下几个特点：
  - 有**取消回调**（`cancel/cancel_data`，在 DiT 的两步之间轮询），能接到我们的 `CancelToken`。
  - 有 `ModelStore`，支持两种显存策略：STRICT（同一时间只有一个模块驻留，适合 8 GB）和 keep-loaded。
  - 输出是 48 kHz 平面立体声 `float*`，不经过文件。
  - 函数声明没有 `extern "C"`，需要自己包一层很薄的 C 接口，Swift 才能调用。
- `ace-server`（HTTP，1910 行）和 `ace-lm` / `ace-synth`（命令行工具，合计约 530 行）都只是在这套接口外面包了一层。

## 三种方式

| | (a) 静态库 + C 接口，放进 XPC 服务 | (b) 打包 ace-server，XPC 按需启动、走 localhost HTTP | (c) App 外部可选安装 |
|---|---|---|---|
| 签名和公证 | ✅ 静态库编进 XPC 可执行文件，和其他代码一起签名 | ✅ 辅助可执行文件放在 `Contents/Helpers`，单独签名，带 `com.apple.security.inherit` | ⚠️ 我们管不了用户安装的二进制，App 本身不受影响 |
| 沙盒 | ✅ 不需要额外的权限 | ⚠️ 监听端口要 `network.server`，连接要 `network.client`；还要防止其他本地进程访问这个端口（需要 token） | ❌ 沙盒内的 App 要访问外部程序，得用户授权目录或通过脚本桥接 |
| 内存控制 | ✅ 和 MLX 分开放在**单独的 MusicService XPC** 里：崩溃互不影响，用完就能退出、彻底释放；STRICT 策略可用 | ✅ 同样是独立进程 | — |
| 取消 | ✅ 直接用回调 | ⚠️ 要么杀进程，要么另加 HTTP 取消接口 | — |
| 传输 | ✅ 内存里传 `float*` | ⚠️ 走 multipart HTTP，还要编解码 | — |
| 工作量 | 约 3–4 人天：CMake 产出静态 ggml（`BUILD_SHARED_LIBS=OFF`）、C 包装层约 200 行、Swift 封装、构建脚本、测试 | 约 2–3 人天：进程管理、端口和 token、HTTP 客户端、multipart 解析 | 约 1 人天，但体验差 |
| 升级上游 | 跟着头文件的接口变化改包装层 | 跟着 HTTP 协议的变化改 | 用户自己升级 |

## 推荐：(a)

单独做一个 `MusicService.xpc`，静态链接 `libacestep-core.a` 和 ggml，用一层薄的 C 接口给 Swift 调用。理由：

- 取消、内存、数据传输都在同一个进程里，最直接。
- 沙盒里不用开网络权限，不暴露本地端口。
- 和 MLX 推理服务分成两个进程：Metal 的资源互不干扰；8 GB 档位上可以先退出 TTS 服务再生成音乐。

风险：ggml 和 MLX 都自带 Metal shader 库（`default.metallib` / ggml 的嵌入式 metallib）。只要放在不同的 XPC 里，就不会冲突。
