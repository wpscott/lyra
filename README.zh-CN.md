# Lyra

[English](README.md) | 简体中文

> 本文译自英文版 [README](README.md)，两者不一致时以英文版为准。其他文档目前只有英文版。

Lyra 是 Windows 上的歌词渲染器。它从系统媒体会话（SMTC）读取播放状态，而不依赖播放器插件。最终目标是一个核心、两种交付形式：一个独立的 C ABI DLL，负责绘制悬浮窗；一个原生 OBS 源，通过 libobs 渲染同一个场景。

现状：先播放一首歌，然后运行 `lyra-host`（使用 DLL 的悬浮窗），或者在 OBS 中添加 `Lyra Overlay` 源。两者都会查找歌词、跟随播放进度并绘制同一个场景，只是呈现方式不同。

## 代码结构

| Crate | 职责 | 依赖 |
| --- | --- | --- |
| `lyra-model` | 行/音节模型、时间轴游标、校验 | 无 |
| `lyra-parse` | 格式识别，以及 LRC、增强型 LRC、Lyricify Syllable/Lines、QRC、KRC、YRC 和 TTML 的解析 | `lyra-model`、`flate2` |
| `lyra-clock` | 媒体时钟：外推、漂移的平滑校正、跳转检测 | 无 |
| `lyra-scene` | 排版，以及与后端无关的绘制列表 | `lyra-model` |
| `lyra-style` | 样式包：schema、解析、转换为主题 | `lyra-scene`、`serde_json` |
| `lyra-resolve` | 本地文件、LRU 缓存、五个歌词源与匹配 | `serde_json`、`flate2`、`aes`、`md-5`、`windows` |
| `lyra-smtc` | 会话管理器监听、事件流、根据 FILETIME 计算报告距今的时间 | `windows` |
| `lyra-players` | 从酷狗音乐和网易云音乐的进程内存读取播放进度 | `windows` |
| `lyra-spectrum` | 供频谱源使用的 64 频段 FFT 分析器 | 无 |
| `lyra-render` | 字形光栅化、字体查找、PNG 写出、分层窗口 | `ab_glyph`、`image`、`windows` |
| `lyra-abi` | C ABI、引擎生命周期，以及 cdylib `lyra_overlay.dll` | 全部 |
| `lyra-cli` | 预览工具：输出全文、定位到某一时刻、文本摘要、播放、实时跟随 | 全部 |
| `lyra-demo` | 把一帧输出为 PNG，或打开实时悬浮窗 | 全部 |
| `lyra-obs` | OBS Studio 源插件 `lyra_obs.dll` | 全部 + libobs |
| `lyra-host` | 黑盒式的 C 风格宿主程序，在运行时加载 DLL | 仅 `windows` |

模型、时钟、场景和频谱分析器都是纯 `std` 实现。

## 快速开始

```powershell
cargo test --workspace                            # 656 个测试
cargo build -p lyra-abi                            # 生成 lyra_overlay.dll
cargo run -p lyra-host -- --seconds 30              # 通过 C ABI 驱动 DLL
cargo run -p lyra-resolve --bin lyra-cache -- --help  # 查看或修复歌词缓存

# 先播放一首歌，然后：
cargo run -p lyra-demo -- --window --follow

# 使用指定的歌词文件，不去查找
cargo run -p lyra-demo -- fixtures/demo.lrc --window --follow

# 把一帧输出为 PNG
cargo run -p lyra-demo -- fixtures/demo.lrc --at 9800 --out frame.png

# 使用样式包，而不是临时的命令行参数
cargo run -p lyra-demo -- fixtures/bilingual.lrc --at 2200 --out styled.png --style styles/folia-night

# 分享样式包之前先校验
cargo run -p lyra-style -- check styles/rose-garden

# 同一会话的纯文本预览
cargo run -p lyra-cli -- fixtures/demo.lrc --follow
```

`--window` 会在屏幕高度 55% 处创建一个无边框、鼠标穿透、始终置顶的条形窗口；在启动它的控制台中按 Esc 即可关闭。不指定歌词文件时，`lyra-demo` 会为正在播放的歌曲查找歌词。

值得了解的选项：`--cache DIR` 和 `--library DIR`（存放 `Artist - Title.lrc`，即“歌手 - 歌名”文件的文件夹）、`--backdrop light|dark|none`、`--shadow none`、`--seconds N`。`--frame PNG --frame-at SECONDS` 会在歌词到达后写出一帧实时画面，逐个检查各播放器时就用它。其余选项见 `--help`。

## 歌词查找流程

同一首歌每次暂停、跳转或重新选中时都会再次查询，因此代价低的途径排在前面：

1. **运行期缓存**：本次运行中最近查到的 1000 首歌，保存在内存里。
2. **本地歌词库**：每个 `--library` 目录，按文件名打分，因此 `Taylor Swift - Cruel Summer.lrc` 胜过任何模糊匹配，而写着其他歌手的文件不会被采用。支持 `.ttml`、`.qrc`、`.krc`、`.yrc`、`.syl`、`.lrc`、`.lines` 和 `.txt`，同一首歌有多个文件时也按这个顺序选用；编码可以是 UTF-8、UTF-16 或 GBK。
3. **磁盘缓存**：跨多次运行保留最近的 1000 首歌，最久未使用的最先淘汰。位于 `%LOCALAPPDATA%\lyra\lyrics`，用户配置目录受限时退回到 `%APPDATA%` 和 `%TEMP%`；其中的 `index.json` 记录歌曲标识、来源和使用次数。
4. **同时查询所有网络歌词源**，每个源一个线程：

   | 歌词源 | 格式 | 时间精度 |
   | --- | --- | --- |
   | QQ 音乐 | QRC | 逐字 |
   | 酷狗音乐 | KRC | 逐字 |
   | 网易云音乐 | YRC，其次 LRC | 歌曲有逐字歌词时为逐字 |
   | LRCLIB | LRC | 逐行 |
   | Apple Music | TTML | 需要订阅者令牌 |

   首先保证歌曲正确：歌名和歌手都一致的结果，胜过只有歌名相同的结果。条件相同时看质量，而不看谁先返回：逐字优先于逐行，精确匹配优先于搜索所得。只要还有别的源给出结果，失败的源就会被忽略。只有网易云音乐提供翻译；当它和胜出的源都有这首歌时，翻译会放到胜出歌词的对应行下方。

匹配之前先对两边做归一化：去掉括号及其中的内容，去掉标点，忽略大小写，保留中日韩文字。得分以歌名为主，其次是歌手，时长用来区分同分的候选；得分低于 0.55 的候选会被拒绝，以免显示错误的歌词。

如果匹配到的歌词仍然不对，可以把它删除并拒绝再次使用，参见 [docs/lyric-caching.md](docs/lyric-caching.md)：

```powershell
cargo run -p lyra-resolve --bin lyra-cache -- --list
cargo run -p lyra-resolve --bin lyra-cache -- --forget "稻香"
```

查找在单独的线程上进行，因此五个并行的网络往返不会卡住任何一帧。

## 没有播放器时如何验证

`fake-player` 会发布一个静音的 MediaPlayer 会话，还可以冒充某首歌曲，从而端到端地走完查找流程：

```powershell
# 终端 1：任意音频文件，但会话看起来是一首真实的歌曲
cargo run -p lyra-smtc --bin fake-player -- "C:\path\track.flac" --seconds 60 --title "Cruel Summer" --artist "Taylor Swift"

# 终端 2
cargo run -p lyra-demo -- --window --follow --seconds 60
cargo run -p lyra-smtc --bin smtc-probe -- --seconds 20
```

在开发机上实测：MediaPlayer 大约每六秒刷新一次时间轴，`LastUpdatedTime` 的误差在 200 ms 以内，从第二次报告起，时钟与每次报告的误差都是 0 ms。VLC 3.x 根本不发布会话，这正是需要这个测试工具的原因。

## 已实现的功能

- LRC 的各种变体、增强型 LRC 的逐字时间、Lyricify Syllable 和 Lyricify Lines。
- 通过 SMTC 获取元数据、时长、播放状态、播放速度和时间轴。
- 多个播放器并存：枚举所有会话，优先选用正在播放的，其次选用 Windows 认定的当前会话。
- 有些播放器不发布时间轴（网易云音乐和酷狗就是这样）：版本已知时，直接从播放器自身的进程内存读取进度，否则退回到按实际流逝的时间估算；参见 [docs/player-memory.md](docs/player-memory.md)。`smtc-probe --solo cloudmusic` 会暂停其他播放器、只播放这一个，`LYRA_SMTC_APP=cloudmusic` 则把监听固定到它。`--play`、`--pause`、`--toggle`、`--next`、`--prev` 和 `--seek <ms>` 也可以指定某个播放器，或用 `all` 表示全部。
- 时钟能应对稀疏、有时还过时的报告，带有跳转检测，校正量逐渐衰减，从不突跳。
- 逐字和逐行歌词都采用卡拉 OK 式排版，染色画成一条前缘柔和的连续边界，而不是一个字一个字地跳。
- 对唱歌词靠向各自歌手的一侧；和声居中、较暗，并让位于它所伴随的主唱行。
- 双语歌词会合并成一行原文加译文：LRC 或 Lyricify Lines 中时间戳相同的两行、Lyricify Syllable 中带时间的行之后的纯文本行，以及 TTML 中的 `x-translation` span。如果一行原文下面跟着多行，其中最后一个用拉丁字母书写的行是罗马音。
- 凡是带有 `[offset:]` 标签的格式都支持该标签，正值表示提前。
- 日文振假名：`東京《とうきょう》`、`東京(とうきょう)` 和 `{東京|とうきょう}` 会变成标在当前行上方的读音。前两种写法只有在括号内是假名、且前面是汉字时才算数，因此 `(yeah)` 和“电影《不能说的秘密》”这样的标题会原样保留。
- 使用真实的系统字体光栅化，每个字符的步进宽度取自实际绘制所用的同一字体；文字带有一圈深色阴影，在明亮的桌面上也能看清。
- 逐像素透明的分层窗口，鼠标穿透、始终置顶，可以按序号放到任意显示器上。
- 歌词查找：本地文件、两个 LRU 缓存，以及并行查询的五个歌词源，匹配时会考虑时长。文件名会分别按“歌手 - 歌名”和“歌名 - 歌手”打分。网易云音乐的条目带有翻译时会一并取回，即使另一个源的时间精度更好，翻译也会保留。它的搜索结果带有时长，因此适用同样的时长规则。
- 来自 QQ 音乐（QRC）、酷狗（KRC）和网易云音乐（YRC）的逐字时间：歌词源提供时，染色按字推进，而不是按行推进。Apple 的 TTML 可以解析，但只有持订阅者令牌才能获取。
- 匹配会拒绝时长相差超过十秒的候选，对多位歌手逐个比较，并在歌名带括号时去掉后缀再试一次。
- 专辑封面取自媒体会话或文件，每首歌合成一次模糊背景，在文字后方缓慢漂移。
- 已唱颜色可以取自封面：最鲜艳的色相成为卡拉 OK 颜色，并提亮到在深色背景上清晰可读。
- 当前行已唱的部分可以带发光效果：用已唱颜色绘制两圈副本，位于阴影之下。默认关闭，因为它会使每帧耗时增加约一倍，而真正的模糊处理开销会更小。
- 没有内容可显示时给出提示：等待中、查找中或没有匹配。

## 性能

`lyra-demo --bench N` 渲染 N 帧并报告开销。以下是 Release 构建、400 帧、i9-12900KS 上的结果：

| 画布 | 纯色面板 | 封面背景 |
| --- | --- | --- |
| 1280x300 | 0.21 ms | 0.26 ms |
| 1920x1080 | 1.79 ms | 2.77 ms |
| 3840x2160 | 5.54 ms | 7.65 ms |

第一帧较慢，因为要填充字形缓存；以上是稳定之后的数值。`fill_rect` 只计算一次颜色并整行写入；画布还是空的时候，渲染器直接写入预乘后的矩形，而不做混合。这两条路径使 4K 面板保持在 6 毫秒以内。

## 尚未实现的功能与已知限制

- GPU 后端。目前由 CPU 光栅化到 DIB 再呈现：1280x300 时没有问题，4K 加模糊背景时则不行。
- 中日韩竖排：尚未实现。
- Apple Music 需要 `LYRA_APPLE_MEDIA_TOKEN`；匿名方式无法取得它的歌词。
- 过长的行不会换行，而是缩小字号，放进左右边距之间。
- 文字逐字符绘制，既不做字形整形（shaping），也不做重新排序，因此阿拉伯文、希伯来文和印度系文字显示不正确。
- 通过 C ABI 无法忘记缓存条目，也无法拒绝某份歌词；`lyra-cache` 可以。

## 设计说明

**以时钟为准**。SMTC 报告一个播放位置以及该位置有效的时刻，随后几秒都没有动静。时钟以这一对数据为锚点，按播放速率外推，并以逐渐衰减的偏移量进行校正，使显示的位置在采样瞬间保持连续。`observe_age` 选择把位置向前推算，而不是把时间戳往回拨，因为一份报告产生至今的时间可能比时钟自身的运行时间还长。

**时钟在每次报告时重新锚定**。用带抖动的报告模拟 45 分钟，其间有一次跳转、一次暂停和两次速率变化，测出了 142 秒的漂移：`raw_us` 用当前速率缩放整个区段，于是速率变化只换了乘数而没有移动锚点，等于改写了已经流逝的时间。在采用新速率之前先在当前时刻重新锚定即可修正，现在每次报告都会这样做，这也消除了一种该测试看不到的过冲：测试中每六秒才有一次报告，那时上一次校正总是已经结束。

**场景是扁平的命令列表**。`lyra-scene` 从不接触设备，因此同一份输出可以交给 CPU 光栅化器，可以在测试中变成文本摘要，将来还可以交给 OBS 内的 `gs_*` 后端。

**先用 CPU**。分层窗口加上 `ab_glyph`，一个下午就做出了能用的悬浮窗，而且每一帧都可以作为 PNG 做差异对比。GPU 路径只是同一个 `Scene` 背后的性能改动。

**不用 HTTP crate**。rustls 需要 C 编译器，而开发机上安装的 MSVC 无法运行 C 编译器，因此查找模块直接调用 WinHTTP：TLS、代理检测和超时都由操作系统提供。

## 歌词特效

羽化染色、渐变填充、发光、圆角面板、粒子和频谱已经实现；发光会使每帧耗时增加约一倍，因为它是一圈副本，而不是模糊。

计划为中文和日文提供竖排（縦書き）布局。它接受汉字、假名、中日韩标点和数字；含有拉丁字母或谚文的歌词则横排显示，因为竖排中的拉丁字母需要旋转，而渲染器还没有这个能力。

## C ABI

`cargo build -p lyra-abi` 会生成 `target/<profile>/lyra_overlay.dll` 及其导入库。头文件是 [lyra_overlay.h](crates/lyra-abi/include/lyra_overlay.h)。

```c
LyraOptions options = { .struct_size = sizeof(LyraOptions), .width = 1280, .height = 300,
                       .top_fraction = 0.55f,
                       .flags = LYRA_FLAG_FOLLOW | LYRA_FLAG_RESOLVE | LYRA_FLAG_WINDOW };
LyraEngine *engine = lyra_create(&options);
lyra_set_event_callback(engine, state, on_event);
lyra_start(engine);
/* ... */
lyra_destroy(engine);   /* 会先停止运行时线程 */
```

共有十五个导出函数，名称未经修饰：

```text
lyra_abi_version  lyra_create  lyra_destroy  lyra_start  lyra_stop
lyra_is_running   lyra_set_event_callback  lyra_set_lyrics_text
lyra_set_offset_ms  lyra_set_style  lyra_reload_style  lyra_style_json
lyra_set_sprite   lyra_render_frame  lyra_last_error
```

值得了解的约定：

- 每个入口都包在 `catch_unwind` 中；panic 会变成 `LYRA_E_INTERNAL`，栈展开不会进入宿主程序。
- 创建时会检查 `struct_size`。`library_dir` 之后的字段是可选的：用较短版本的头文件编译的调用方传入对应的大小，得到默认值；完整的结构体则带有字体族、字号和颜色。
- 字体族名通过 Windows 字体注册表解析，因此 `font_family` 填写 `Segoe UI` 这样的名称，而不是路径；两者都设置时，以 `font_path` 为准。一个注册表值可以包含多个字体族，例如 `Microsoft YaHei & Microsoft YaHei UI`，用其中任何一个名称都能找到同一个文件。注册表中没有的名称，例如 `微软雅黑`，交给 Windows 查找，它也认得字体族在其他语言中的名称。
- `font_style` 是位标志：1 为粗体，2 为斜体。字体族没有所请求的款式时，退回到它自带的最接近的一款；没有粗体的字体族会以加粗的笔画绘制。查找时先读当前用户的字体注册表项，再读整台计算机的。
- `art_path` 指向用作背景的 PNG 或 JPEG，并取代媒体会话提供的缩略图。
- `lyra_set_style` 接受样式包的文件夹或其中的 `style.json`。样式包自带字体、字号和颜色；选项中设置了的内容优先于样式包。
- `monitor` 选择悬浮窗所在的显示器；`0` 是主显示器，序号超出范围时也退回主显示器。
- `LYRA_FLAG_KEEP_TRANSLATION_LINES`（8）让双语的两行都保留在时间轴上，而不合并，适用于相同时间戳表示两位歌手、而不是两种语言的文件。
- 错误以负数代码返回，并可以用 `lyra_last_error` 取得线程局部的错误消息。
- 事件是在运行时线程上发出的 JSON：`READY`、`TRACK`、`LYRICS`、`LINE`、`CLOSED`、`ERROR`、`STOPPED`。样式包的警告是在加载它的线程上发出的 `ERROR` 事件。想自行绘制界面的宿主程序可以不设置任何窗口标志、直接使用 `LINE` 事件，也可以设置 `LYRA_FLAG_OFFSCREEN` 并用 `lyra_render_frame` 复制画面。
- 自行结束的引擎会用 `STOPPED` 告知，并且可以再次启动。样式、歌词和偏移在停止之后仍然保留。
- `lyra_destroy` 会等待运行时线程结束，因此宿主程序不会在某一帧尚未完成时就开始清理。之后可以卸载 DLL；如果还有查找在等待服务器，DLL 会自行留在进程中。

`lyra-host` 是一个 300 行的宿主程序，用 `GetProcAddress` 解析每个符号；`crates/lyra-abi/tests/abi_load.rs` 在 `cargo test` 中做同样的事。两者都不链接工作区里的 crate，这正是用意所在：结构体布局、调用约定和生命周期都跨越 DLL 边界得到检验。

## OBS 插件

`lyra-obs` 生成 `lyra_obs.dll`，这是一个 OBS 30 源插件，渲染与悬浮窗相同的 `Scene`。

OBS 按界面语言显示这两个源的名称：英文界面显示 **Lyra Overlay** 和 **Lyra Spectrum**，简体中文界面显示 **Lyra 歌词叠加** 和 **Lyra 频谱**。语言跟随 Windows，也可以用 `LYRA_OBS_LANG` 覆盖。内部源 ID 保持不变，因此已有场景在任一种语言下都能保留原来的源。

### 安装插件

普通安装直接运行发行版中的 `Lyra-OBS-Setup-<version>.exe` 并按向导操作。安装程序会自动找到已安装的 64 位 OBS Studio。便携版或安装在其他位置的 OBS，请浏览选择包含 `bin\64bit\obs64.exe` 的文件夹。安装程序从该可执行文件读取 OBS 版本，只安装对应版本会加载的布局：

| OBS Studio | 如何选择 | 插件文件位置 |
| --- | --- | --- |
| 33 及更高版本，安装版 | 自动作为默认项 | `%ProgramData%\obs-studio\plugins\lyra_obs\` |
| 33 及更高版本，便携版 | 浏览选择 OBS 文件夹 | `<obs>\plugins\lyra_obs\` |
| 30 至 32，安装版 | 自动检测或浏览选择 | `%ProgramFiles%\obs-studio\obs-plugins\64bit\lyra_obs.dll` 和 `%ProgramFiles%\obs-studio\data\obs-plugins\lyra_obs\` |
| 30 至 32，便携版 | 浏览选择 OBS 文件夹 | `<obs>\obs-plugins\64bit\lyra_obs.dll` 和 `<obs>\data\obs-plugins\lyra_obs\` |

安装程序需要管理员权限。安装、升级或卸载前请先关闭 OBS。要升级，直接用较新的安装程序覆盖安装旧版本。要移除插件，请在 Windows“设置”的“已安装的应用”中卸载 **Lyra OBS Plugin**，或运行插件文件夹中的 `unins000.exe`。卸载程序只删除它安装的文件；你在 `styles` 下添加的自定义样式包，以及位于 `%LOCALAPPDATA%\lyra\obs\lyrics` 的歌词缓存都会保留。

向导提供英文和简体中文，并跟随 Windows 显示语言；也可以用 `/LANG=english` 或 `/LANG=chinesesimplified` 明确指定。`/OBSROOT=<folder>` 可以为无人值守安装预选 OBS 文件夹，例如：

```powershell
Lyra-OBS-Setup-1.2.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /OBSROOT="D:\OBS\obs-studio"
```

发布流程目前没有为安装程序进行 Authenticode 签名，因此 Windows SmartScreen 可能会要求确认；发行说明中列出了它的 SHA-256。

### 构建插件

```powershell
./scripts/make-obs-lib.ps1      # 从已安装的 obs.dll 生成导入库
cargo build -p lyra-obs --release
# OBS 33 及更高版本：把 lyra_obs.dll 复制到
#   <obs>/plugins/lyra_obs/            （便携版）或
#   C:\ProgramData\obs-studio\plugins\lyra_obs\
# OBS 32 及更低版本：把它复制到 <obs>/obs-plugins/64bit/
# 然后在场景中添加 Lyra Overlay 源
```

没有导入库时，`cargo` 会跳过这个插件。有导入库时，测试会针对真实的 libobs 运行，因此必须能找到 `obs.dll`：运行 `cargo test` 之前，先把 OBS 的 `bin/64bit` 文件夹加入 `PATH`。

有五件事必须做对，而每一件都至少错过一次：

- **导入库**。OBS 提供 `obs.dll`，但不提供 `obs.lib`。脚本根据导出表生成一个（`dumpbin` + `lib`），这也让插件与将要加载它的运行时对应起来。整个过程不需要 C 编译器，因为开发机上的 MSVC 无法运行 `cl.exe`。
- **`obs_module_set_pointer`**。它由 `OBS_DECLARE_MODULE()` 定义，libobs 会拒绝任何没有导出它的模块。这个失败只以 debug 级别记入日志，看起来就像 DLL 从未被扫描过。
- **截短的 `obs_source_info`**。结构体只声明到 `video_render`，并用 `obs_register_source_s(&info, 128)` 注册。OBS 恰好复制（memcpy）这么多字节，因此插件只需与运行中的 libobs 的公共前缀一致，这正是 OBS 提供的兼容机制。
- **`obs_source_draw` 需要已激活的 effect**。使用 `OBS_SOURCE_CUSTOM_DRAW` 时没有绑定 effect，每一帧都会在日志里留下“no active effect!”。现在这个源只声明 `OBS_SOURCE_VIDEO`，并调用 `obs_source_draw`，由它绑定默认 effect、其 `image` 参数和顶点着色器。单独调用 `gs_draw_sprite` 不会绑定任何着色器。
- **下拉列表背后的数值**。`OBS_COMBO_TYPE_LIST` 是 2，字符串格式是 3。0 在两个枚举中都表示“无效”，这时 libobs 会一声不响地丢弃每个条目，列表就一直是空的。

设置项：宽度和高度（新建的源为 600×300 像素），以毫秒为单位的歌词偏移，字体，已唱颜色及是否改为从封面取色，未唱和非当前行的颜色（OBS 的颜色值为 `0xBBGGRR`），文字描边及其宽度和颜色，是否将封面显示为背景，透明背景或背景颜色，以及样式包。偏移直接作用于时钟，因此移动的是时间轴，而不是文字。

字体通过 OBS 自带的字体对话框选择，而不是文本框。字体、样式和大小有效；删除线和下划线这两种效果无效。字体为空时使用覆盖中日韩文字的系统字体，大小为零时根据源的高度推算。字体按对话框显示的名称查找，在中文桌面上是 `微软雅黑` 而不是 `Microsoft YaHei`。选择粗体字形会使用该字体族的粗体；没有粗体的字体族，例如黑体和楷体，会像 Windows 那样以加粗的笔画绘制。在对话框中选定字体也会一并设定大小，单位为像素。

背景默认透明：文字周围的画布 alpha 保持为零，因此这个源直接叠加在场景上，而不会画出面板。关闭“透明背景”后，歌曲封面会显示在文字后方。没有封面时改为绘制背景颜色；关闭“将封面显示为背景”时则始终绘制背景颜色。文字块位于源高度的中间。

“样式包”列表按文件夹名列出插件 `data/styles` 下的文件夹。样式包自带颜色、字号、字体和面板，没有改动过的设置项不会覆盖它们。改动过的设置项优先于样式包：改了字体大小，译文会随之缩放；改了已唱颜色，会取代样式包的渐变；手动打开“透明背景”，会隐藏样式包的面板。手动切换“文字描边”会添加描边或去掉样式包的描边；改了描边宽度或颜色，会改变样式包自带的描边。对话框中的“默认值”按钮会清除所有改动，包括所选的样式包。

插件的缓存位于 `%LOCALAPPDATA%\lyra\obs\lyrics`，与独立悬浮窗的缓存分开，因为两者是不同的程序；这个路径无需配置，加载时会写入 OBS 日志。用 `lyra-cache --obs` 可以操作它。

设置项的标签和画面上的提示都有翻译。语言跟随 Windows，可以用 `LYRA_OBS_LANG` 覆盖，不支持的语言标签会退回英文。翻译文件以 `data/locale/<tag>.ini` 的形式随模块提供：

```ini
Width="宽度"
NoticeMissing="没有找到带时间轴的歌词"
```

插件自行读取这些文件，而不调用 libobs 的 `obs_module_get_locale_text`，因为后者在开发机上曾使 OBS 33.0.3 崩溃：日志停在这个调用处，下次启动时报告上次没有正常关闭。

源的设置中有与 `lyra-cache` 相同的修复功能：“忘记当前歌词”会拒绝正在显示的歌词，并重新查找这首歌；“重新信任此歌曲”会清除这些拒绝记录。

同一个 DLL 还注册了第二个源 `Lyra Spectrum`。它通过 `obs_add_raw_audio_callback` 读取最终混音，运行 `lyra-spectrum` 中的 64 频段分析器，并以从“低频颜色”到“高频颜色”的过渡色绘制各频段。换用其他频段数时，显示的频率范围不变：柱数较少时取每组中最响的频段，较多时在相邻频段之间插值补足。共有九种样式：柱状、镜像、分段（LED 方块）、峰值帽（每根柱上有峰值标记）、曲线（曲线下方填充阴影）、点阵、环形（围绕圆圈的辐条）、瀑布（时间沿画面向下推移）和山脊（过去的每一帧是一道山脊）。它的设置项有宽度、高度、样式、频段数、灵敏度、两种颜色和背景开关。`LYRA_SPECTRUM_DEBUG=1` 会每秒两次把峰值及其所在频段写入 OBS 日志。

画面作为一张 `GS_DYNAMIC` BGRA 纹理上传。libobs 按非预乘 alpha 混合，因此预乘的画布在上传时会还原为非预乘。

## 发布

`scripts/release.ps1` 构建整个工作区，并在 `dist/` 中写出三个压缩包和 OBS 安装程序：

- `lyra-<version>.zip`：`lyra_overlay.dll`、`lyra_overlay.lib`、`include/lyra_overlay.h` 和各文档。
- `lyra-obs-<version>-obs33.zip`：用于 OBS 33 及更高版本。`lyra_obs.dll` 位于 `plugins/lyra_obs/`，界面翻译在同目录下的 `data/locale/`，样式包在 `data/styles/`。文件夹必须与模块同名：OBS 查找的是 `plugins/<name>/<name>.dll`。
- `lyra-obs-<version>-obs32.zip`：用于 OBS 32 及更低版本。`lyra_obs.dll` 位于 `obs-plugins/64bit/`，界面翻译在 `data/obs-plugins/lyra_obs/locale/`，样式包在 `data/obs-plugins/lyra_obs/styles/`。
- `Lyra-OBS-Setup-<version>.exe`：适用于 64 位 OBS Studio 30 及更高版本的可选向导。它内含两种目录布局，根据所选 OBS 的版本选用其中一种，可以安装到安装版或便携版。界面提供英文和简体中文。

两个 OBS 压缩包各自只含一份插件，目录布局对应其适用的 OBS 版本，并附带与覆盖层压缩包相同的文档。OBS 33 及更高版本的压缩包，便携版解压到 OBS 目录，安装版解压到 `%ProgramData%\obs-studio`。OBS 30 至 32 的压缩包在两种情况下都解压到 OBS 目录；安装版 OBS 30 至 32 的目录是 `%ProgramFiles%\obs-studio`。

`scripts/build-installer.ps1` 使用 [Inno Setup 7](https://www.innosetup.com/) 从暂存的 OBS 文件树编译安装程序。`-Iscc <path>` 可以指定默认安装位置以外的编译器，`-Dist` 可以指定另一处暂存目录。Inno Setup 生成未签名的可执行文件；维护者可以在编译完成后用自己的代码签名工具为它签名。

文档包括中英文 README、更新日志、两份许可证文件、[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)，以及 `licenses` 文件夹，其中是链接进 DLL 的各个 crate 的许可证。如果某个 crate 没有许可证文件，脚本就会停止。`-Output target/trial` 可以把结果写到 `dist/` 以外的位置。

### GitHub Actions 发布

推送类似 `v1.2.0` 的版本标签会启动 `.github/workflows/release.yml`，在 `windows-latest` 运行器上构建并发布 GitHub Release。要重新构建已有标签，打开 Actions，选择 **Release**，点击 **Run workflow** 并输入该标签。当标签与 `Cargo.toml` 中的 `v<version>` 不一致时，工作流会报错退出。

工作流安装 Rust stable 和 Inno Setup 7.1.0，下载官方 OBS Studio 33.0.3 Windows x64 压缩包，并核对两处固定的 SHA-256。它生成 `obs.lib`，运行 `cargo test --release --workspace`，然后调用 `scripts/release.ps1`。`scripts/collect-release.ps1` 汇总原始的 `lyra_overlay.dll` 和 `lyra_obs.dll`、三个压缩包、安装程序，以及覆盖这些文件的 `SHA256SUMS.txt`。正常安装 OBS 插件请使用压缩包或安装程序：单独的 `lyra_obs.dll` 不带界面翻译和样式包。

同一批文件也作为工作流产物 `lyra-<version>-windows-x64` 保存。标签构建或手动运行的最后一步使用内置的 `GITHUB_TOKEN` 创建发行版；发行版已存在时，它用 `--clobber` 上传更新后的文件。工作流不需要个人访问令牌，也不会对安装程序进行 Authenticode 签名。

OBS 插件针对 30.0.0 的 libobs ABI 构建，无需改动即可在更高版本上加载：源结构体注册时带有自身的大小，因此较新的 OBS 只会读取其中确实存在的字段。在 OBS 33.0.3 上，日志显示 `obs_init_module(lyra_obs.dll)` 成功，并有一行提示信息列出两个版本号。

## 后续计划

1. 当画面在 4K 下需要的不只是文字时，加入 D3D11 后端。
2. OBS 源内的标签：逐行设置译文样式、对唱分栏。
3. 封面动画：在漂移之外加入缓慢缩放。

## 文档

| 文档 | 内容 |
| --- | --- |
| [docs/lyric-resolution.md](docs/lyric-resolution.md) | 五个现有工具如何找到正确的歌词，以及本项目的做法有何不同 |
| [docs/player-memory.md](docs/player-memory.md) | 从酷狗音乐和网易云音乐读取播放进度，以及一个地址能有多持久 |
| [docs/lyric-caching.md](docs/lyric-caching.md) | 两个 LRU 缓存、并行查找，以及如何修复错误的匹配 |
| [docs/style-authoring.md](docs/style-authoring.md) | 编写样式包：每个字段、装饰、粒子，以及 `lyra-style` 校验工具 |
| [CHANGELOG.md](CHANGELOG.md) | 每个版本包含的内容 |
| [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) | 移植代码的许可证 |

## 致谢

本项目建立在他人的工作之上，有几个部分正是因为这些工作才得以存在。所列许可证均为上游项目的许可证。

### 采用的算法与数据

| 项目 | 许可证 | 取用的内容 |
| --- | --- | --- |
| [WXRIW/QQMusicDecoder](https://github.com/WXRIW/QQMusicDecoder) | MIT | QQ 的 DES 变体（`qdec/des.rs`），移植而来，并与其输出核对过 |
| [Lyricify-Lyrics-Helper](https://github.com/WXRIW/Lyricify-Lyrics-Helper) | Apache-2.0 | KRC 解码（XOR 和 zlib）、QRC 与 YRC 的语法，以及 QRC 负载的结构 |
| [af-desktop/AF-Media-Bar](https://github.com/af-desktop/AF-Media-Bar) | MIT | 酷狗音乐和网易云音乐如何报告播放进度：偏移、特征码、DirectShow 状态检查，以及失败即停用（fail-closed）的规则（`lyra-players`） |
| [Binaryify/NeteaseCloudMusicApi](https://github.com/Binaryify/NeteaseCloudMusicApi) | MIT | 用于 YRC 的 eapi 签名方案（AES-128-ECB 与 MD5 摘要） |
| [B-Con/crypto-algorithms](https://github.com/B-Con/crypto-algorithms) | 公有领域 | `des.c`，QQ 变体的前身 |

### 仅作研究、未复制代码

[163MusicLyrics](https://github.com/jitwxs/163MusicLyrics)、[VutronMusic](https://github.com/stark81/VutronMusic)、[xmcp/QRCD](https://github.com/xmcp/QRCD) 和 [MC-dusk/QRCD_M](https://github.com/MC-dusk/QRCD_M)、[tomakino/qrckit](https://github.com/tomakino/qrckit)、[NeteaseCloudMusicApiEnhanced](https://github.com/NeteaseCloudMusicApiEnhanced/api-enhanced)、[UnblockNeteaseMusic](https://github.com/UnblockNeteaseMusic/server)：研究它们如何取得逐字歌词，以及限制设在哪里。没有取用任何代码。

### 标准

中日韩竖排参考 [JLReq](https://www.w3.org/TR/jlreq/) 和 [Clreq](https://www.w3.org/TR/clreq/)。

## 许可证

MIT OR Apache-2.0（任选其一）。

依赖项：`ab_glyph` 仅以 Apache-2.0 授权；`image`、`serde`、`serde_json`、`flate2`、`aes`、`md-5` 和 `windows` 为 MIT OR Apache-2.0。移植的部分保留 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) 中的声明。仓库中没有 GPL 代码，唯一曾有的一份已由提交 `81865cc` 替换。
