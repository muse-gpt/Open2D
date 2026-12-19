# 回头应答 · 月汐

在仓根构建 Open2D 的公开 SDK 后运行以下命令。使用 Node 24、Rust 和带 libx264 的 FFmpeg。插画导入工具只装在忽略的 out/ 目录。

```
npm install --prefix out/illustration --no-audit --no-fund @resvg/resvg-js@2.6.2
cargo build --release -p open2d --example return_answer
node examples/return-answer/build.mjs
```

加 --proof 只生成七张审图帧。完整运行后打开 output/play.html。art.mjs 定义分件原画，build.mjs 定义镜头、曝光、换装及动作；输出的 project.json 与 runtime-package.json 为自带 RGBA 的独立工程和运行包。编译后的批处理例子只调用 Open2D 公共 Rust API。当前是单人无声预演。
