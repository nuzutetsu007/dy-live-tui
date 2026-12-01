mod abogus;
mod app;
mod danmaku;
mod discover;
mod douyin;
mod history;
mod mpv;
mod ui;

use app::{App, Screen};
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{self, stdout, Stdout};
use std::time::Duration;
use std::time::Instant;

type Term = Terminal<CrosstermBackend<Stdout>>;

const HELP: &str = "\
dy-live-tui — 抖音直播间 → 直链 → mpv

用法:
  dy-live-tui [房间号或链接]          进入 TUI（不带参数时自动填入上次房间号）
  dy-live-tui --resolve <房间号>      不启动 TUI，直接打印房间信息与直链
  dy-live-tui --danmaku-probe <房间号> 只连弹幕，把聊天/礼物/在线人数打到终端
  dy-live-tui --dry-run ...           选完后不调 mpv，只把直链写到缓存文件

参数:
  -n, --dry-run          只解析/探测，不启动 mpv（直链写到 ~/.cache/dy-live-tui/last-url）
      --resolve <rid>    非交互模式
      --danmaku-probe <rid>  弹幕探针（默认 20 秒）
      --danmaku-seconds <n>  探针运行秒数
      --no-danmaku       播放时不显示弹幕叠加层
  -h, --help             帮助
  -V, --version          版本

TUI 内按键:
  输入页   Enter 解析   Tab 找直播   ↑/↓ 历史导航（第一次只进入）   Ctrl-U 清空   Esc 退出
  历史导航 j/k 或 ↑/↓ 移动（不回绕）  g/G 首尾  x/Space 标记  V 全选
           d/Del 删除  Enter 打开  Esc 返回输入
  找直播   ←/→ 或 h/l 切分区   [ ] 游戏子分区   ↑/↓ 或 j/k 选择   g/G 首尾
           s 人数升/降序   r 下一批   R 从第 1 页重来   Enter 打开   Esc 返回
  列表页   ↑/↓ 或 j/k 选择   g/G 首尾   Enter 播放   f 强制播放   p 重测   r 重解析   Esc 返回（dry-run 退出）   q 退出

找直播:
  输入页按 Tab 进入，只列抖音直播的 8 个一级分区：
  聊天 / 音乐 / 游戏 / 二次元 / 舞蹈 / 文化 / 生活 / 运动（4_101 … 4_108）。
  纯文本列表（主播 / 标题 / 在线人数），无封面。
  数据来自 partition/detail/room/v2 签名接口（纯 Rust a_bogus，真 offset 分页），
  每个分区最多 200 个；签名失败时退回分类页 SSR 热榜（15 个，标题标「热榜回退」）。
  每页 15 个、按需加载，缓存 5 分钟（~/.cache/dy-live-tui/discover-<key>-<offset>.json）。
  r 追加下一页并按房间号去重；R 清空本分区已看记录、从第 1 页重来。
  游戏分区有子分区（综合 / 三角洲 / 王者 / 无畏契约 … ），用 [ / ] 切换；
  s 切换人数升序（小主播在前）/ 降序，默认降序。
  Enter 复用房间号 → 带签名直链 → 探测 → mpv。

历史:
  只记录用 mpv 成功打开（退出码 0）的直播间，存在 ~/.cache/dy-live-tui/history.tsv（最近 12 条）。
  输入页每行：[ ]/[x] 主播名 房间号 标题；启动时自动填入上次房间号，回车即可重看。
  按 ↑/↓ 进入历史导航（第一次只进入）：j/k 移动、g/G 首尾、x/Space 标记、
  V 全选、d/Del 删除、Enter 打开、Esc 返回输入；删除立即写回 history.tsv。
";

fn init() -> io::Result<Term> {
    terminal::enable_raw_mode()?;
    execute!(
        stdout(),
        EnterAlternateScreen,
        crossterm::event::EnableBracketedPaste,
        crossterm::cursor::Hide
    )?;
    let mut term = Terminal::new(CrosstermBackend::new(stdout()))?;
    term.clear()?;
    Ok(term)
}

fn restore(term: &mut Term) -> io::Result<()> {
    terminal::disable_raw_mode()?;
    execute!(
        term.backend_mut(),
        LeaveAlternateScreen,
        crossterm::event::DisableBracketedPaste,
        crossterm::cursor::Show
    )?;
    term.show_cursor()?;
    Ok(())
}

fn cache_path(name: &str) -> std::path::PathBuf {
    history::cache_dir().join(name)
}

fn print_resolve(rid: &str) -> io::Result<()> {
    match douyin::resolve(rid) {
        Ok((room, cands)) => {
            println!(
                "房间: {} · {}\n在线: {}   房间号: {}   status={}",
                room.nick, room.title, room.online, room.rid, room.status
            );
            println!();
            for c in &cands {
                let p = douyin::probe(&c.url);
                let mark = if p.ok() {
                    format!("ok  {:>3}", p.code)
                } else {
                    format!("err {:>3}", p.code)
                };
                let res = if c.res.is_empty() {
                    "-".to_string()
                } else if c.fps > 0 {
                    format!("{}@{}", c.res, c.fps)
                } else {
                    c.res.clone()
                };
                println!(
                    "{:<6} {:<13} {:<4} {} {:>5}ms  {}",
                    c.display_name(),
                    res,
                    c.proto.as_str(),
                    mark,
                    p.ms,
                    c.url
                );
            }
            Ok(())
        }
        Err(e) => {
            eprintln!("解析失败: {e}");
            std::process::exit(1);
        }
    }
}

fn print_danmaku(rid: &str, seconds: u64) -> io::Result<()> {
    let room = match douyin::resolve(rid) {
        Ok((room, _)) => room,
        Err(e) => {
            eprintln!("解析失败: {e}");
            std::process::exit(1);
        }
    };
    if room.id_str.is_empty() {
        eprintln!("接口没有返回 id_str，拿不到弹幕房间号");
        std::process::exit(1);
    }

    let user_id = danmaku::sign::visitor_id();
    let args = danmaku::protocol::Args {
        web_rid: room.rid.clone(),
        room_id: room.id_str.clone(),
        user_id: user_id.clone(),
        cookie: room.cookie.clone(),
    };
    println!("房间: {} · {}", room.nick, room.title);
    println!(
        "room_id={}  user_unique_id={}  运行 {} 秒",
        room.id_str, user_id, seconds
    );
    println!();

    let start = Instant::now();
    let deadline = start + Duration::from_secs(seconds);
    let stop = std::sync::atomic::AtomicBool::new(false);
    danmaku::ws::run(
        &args,
        danmaku::protocol::HANDSHAKE_UA,
        Some(deadline),
        &stop,
        &mut |notice| {
            let at = start.elapsed().as_secs_f64();
            match notice {
                danmaku::ws::Notice::Status(status) => {
                    use danmaku::ws::Status;
                    let text = match status {
                        Status::Connecting { attempt, host } => {
                            format!("连接 {host}（第 {attempt} 次）")
                        }
                        Status::Connected => "已连接".to_string(),
                        Status::Retry {
                            attempt,
                            wait,
                            reason,
                        } => format!("{reason}；{}s 后重连（第 {attempt} 次）", wait.as_secs()),
                        Status::GaveUp { reason } => format!("放弃: {reason}"),
                    };
                    eprintln!("[{at:>5.1}s] {text}");
                }
                danmaku::ws::Notice::Events(events) => {
                    for event in events {
                        let line = match event {
                            danmaku::protocol::Event::Chat { user, text, .. } => {
                                if user.is_empty() {
                                    text
                                } else {
                                    format!("{user}: {text}")
                                }
                            }
                            danmaku::protocol::Event::Gift {
                                user, name, count, ..
                            } => format!("礼物 {user} ×{count} {name}"),
                            danmaku::protocol::Event::Online(value) => {
                                format!("在线 {value}")
                            }
                        };
                        println!("[{at:>5.1}s] {line}");
                    }
                }
            }
        },
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut dry_run = false;
    let mut initial: Option<String> = None;
    let mut resolve_rid: Option<String> = None;
    let mut danmaku_rid: Option<String> = None;
    let mut danmaku_seconds: u64 = 20;
    let mut danmaku = true;

    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("dy-live-tui {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "-n" | "--dry-run" => dry_run = true,
            "--resolve" => resolve_rid = args.next(),
            "--danmaku-probe" => danmaku_rid = args.next(),
            "--no-danmaku" => danmaku = false,
            "--danmaku-seconds" => {
                danmaku_seconds = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or(20);
            }
            other => initial = Some(other.to_string()),
        }
    }

    if let Some(r) = danmaku_rid {
        let rid = douyin::normalize_rid(&r).unwrap_or_else(|| {
            eprintln!("房间号/链接不对: {r}");
            std::process::exit(2);
        });
        return print_danmaku(&rid, danmaku_seconds);
    }

    if let Some(r) = resolve_rid {
        let rid = douyin::normalize_rid(&r).unwrap_or_else(|| {
            eprintln!("房间号/链接不对: {r}");
            std::process::exit(2);
        });
        return print_resolve(&rid);
    }

    // 终端异常时也要还原屏幕
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
        original_hook(info);
    }));

    let mut term = init()?;
    let mut app = App::new(dry_run, initial);

    let result = (|| -> io::Result<()> {
        loop {
            term.draw(|f| ui::draw(f, &app))?;

            app.poll();

            if event::poll(Duration::from_millis(120))? {
                match event::read()? {
                    Event::Key(k) if k.kind != KeyEventKind::Release => app.handle_key(k),
                    Event::Paste(s) => app.paste(&s),
                    _ => {}
                }
            }

            if app.screen != Screen::Input || app.is_probing() {
                app.spin();
            }

            // 播放：暂停 TUI → 交给 mpv → 回来
            if let Some((url, title)) = app.pending_play.take() {
                if app.dry_run {
                    let path = cache_path("last-url");
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(&path, &url);
                    app.msg = format!("dry-run: 直链已写入 {}", path.display());
                } else {
                    let feed = if danmaku {
                        app.room
                            .as_ref()
                            .filter(|r| !r.id_str.is_empty())
                            .map(|room| danmaku::protocol::Args {
                                web_rid: room.rid.clone(),
                                room_id: room.id_str.clone(),
                                user_id: danmaku::sign::visitor_id(),
                                cookie: room.cookie.clone(),
                            })
                    } else {
                        None
                    };
                    restore(&mut term)?;
                    let res = mpv::play(&url, &title, feed);
                    term = init()?;
                    app.on_play_done(res);
                }
            }

            if app.quit {
                break;
            }
        }
        Ok(())
    })();

    restore(&mut term)?;
    result
}
