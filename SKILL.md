---
name: fast-vpk-pack
description: 本仓库的 Rust VPK 打包开发和验证指引，适用于调整目录树、分卷、并行写入和回归测试。
---

# 开发经验索引

按改动范围阅读对应文档。提交和格式化规范见 [AGENTS.md](AGENTS.md)。

- 修改 VPK 序列化、归档路径、并发或覆盖逻辑时，先看[格式与写入](docs/packing.md)。
- 排查打包速度、校验归档、复测兼容性时，先看[验证与性能](docs/validation.md)。
- CLI 契约和可运行示例见 [README.md](README.zh-CN.md)。
