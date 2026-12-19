// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端请求跑在自己的 tokio 运行时上：调用方可以在任何执行器里 await
//! （Swift 经 UniFFI 直接 await、渲染线程的 current_thread 运行时都行）。

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::task::{Context, Poll};

use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::LlmError;

fn runtime() -> Result<&'static Runtime, LlmError> {
    static RT: OnceLock<Result<Runtime, String>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("aw-cloud")
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(|e| LlmError::Other(format!("网络运行时启动失败：{e}")))
}

/// 在云端运行时上执行；返回的 future 被丢弃时任务随之中止（请求被取消）。
pub fn spawn<T, F>(fut: F) -> Result<AbortOnDrop<T>, LlmError>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    Ok(AbortOnDrop(runtime()?.spawn(fut)))
}

pub struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, LlmError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx).map(|r| {
            r.map_err(|e| {
                if e.is_cancelled() {
                    LlmError::Cancelled
                } else {
                    LlmError::Other("请求任务异常退出".into())
                }
            })
        })
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
