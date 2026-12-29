# Murmur Native 应用图标资源

采用「接住」精修 v2（清透哑墨版）：炭黑色开放承接轮廓 + 低饱和青玉灰绿核心，落于暖白纸底（`#F9F8F4`）。

## 资源清单

| 文件 | 尺寸与色彩模式 | 透明通道 | 用途 | SHA-256 |
| --- | --- | --- | --- | --- |
| `icon.png` | `1024×1024` RGB | 无 alpha（不透明满幅暖白底） | `nsh.json` 与 `qa/nsh.json` 打包入口（iOS / App Store Connect 与 macOS 通用输入） | `a0a152404479c360d2273239c51a9bff57bfa3f834117fccb0c76e99f2e7edb2` |
| `icon-macos-1024.png` | `1024×1024` RGBA | 四周 100px 透明留白 + 824px 连续超椭圆底板 | macOS Dock / Finder / 品牌展示母版（对齐 galac 06B 导出规范） | `4fef5d48e59caa1f95c5f05aa625aa3e7bf4fd502970c7701d939c3ac402b570` |
| `foreground-1024.png` | `1024×1024` RGBA | 全透明背景，主体光学居中（660px 安全区） | Icon Composer / Android Adaptive 前景 / 网页叠加复用 | `b7a7f672f4176b630bfa563edb9438078bd459ec86157267329476d991ab58ef` |
| `monochrome-light-1024.png` | `1024×1024` RGBA | 透明背景 + 墨色剪影（`#1E1F1E`） | 浅色背景单色/印刷/模板图标验证 | `7be85190b39a4c30ed1d2de2c261438ed8e83c12ba48a0d6968b769fc38964a2` |
| `monochrome-dark-1024.png` | `1024×1024` RGBA | 透明背景 + 瓷白反白剪影（`#F6F5F0`） | 深色背景反白与 tinted 模式验证 | `7b2cff0594e003eec5ee20f8de3cf7b2516eb30f0948497262d9d955cb7eaa53` |
| `validation-sheet.png` | `1400×1140` RGB | — | 32 / 64 / 128 px、浅/深背景、单色与透明边缘验收图板 | — |

## 接入与验证说明

- `murmur/native/nsh.json` 已配置 `"icon": "assets/icons/icon.png"`，`murmur/native/qa/nsh.json` 已配置 `"icon": "../assets/icons/icon.png"`。
- `icon.png` 为不透明 1024×1024 RGB PNG，符合 iOS App Store Connect 无 alpha 要求，系统将自动施加圆角遮罩。
- 实际真机与模拟器安装后的主屏幕 / Dock 显示效果，需在本地运行 `nsh package --target ios-simulator --run` 或 `nsh package --target macos --run` 后复核。
