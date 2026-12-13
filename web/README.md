# Arcadock Web UI

本目录用于存放 Arcadock 内嵌 Web 前端源码与生产构建产物（`dist/`）。

- MVP 施工阶段将在此初始化轻量前端工程。
- Release 构建时，Rust 后端通过 `rust-embed` 将 `web/dist/` 静态产物内嵌至单个可执行文件中。
