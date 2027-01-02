# 若梦兔工作台

用于 Windows 桌面自动化的本地工作台，支持宏编辑、录制、触发、调试和方案迁移。当前为开发体验版。

- [构建、运行与测试](desktop/README.md)
- [产品规格、开发计划与验收记录](docs/README.md)
- [工作台交互原型](docs/prototype/index.html)

桌面应用在 `desktop/` 中独立构建。根目录的 Cargo 工作区管理 `packs/` 中的共享 Rust 模块。

## 快速启动

安装 Rust MSVC 工具链、Node.js 24 和 WebView2 后，在仓库根目录执行以下命令。

```powershell
Set-Location desktop
npm ci --ignore-scripts
npm start
```

[许可证 MPL-2.0](LICENSE)
