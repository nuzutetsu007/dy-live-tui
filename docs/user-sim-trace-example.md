下面是 `page_model_tracks_every_screen` 的完整追踪（Home → Loading → Quality → Discover → Player）。
生成命令：

```bash
DY_SIM_TRACE=1 cargo test -p dy-live-gui --test user_sim page_model_tracks_every_screen -- --exact --nocapture
```

```text
用户模拟追踪（GUI 状态机）
  1. 启动                           → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | history = 0 条（空）
  2. 输入字符 '4'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 4
     | history = 0 条（空）
  3. 输入字符 '5'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 45
     | history = 0 条（空）
  4. 输入字符 '6'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 456
     | history = 0 条（空）
  5. 输入字符 '4'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 4564
     | history = 0 条（空）
  6. 输入字符 '9'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 45649
     | history = 0 条（空）
  7. 输入字符 '7'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 456497
     | history = 0 条（空）
  8. 输入字符 '9'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 4564979
     | history = 0 条（空）
  9. 输入字符 '0'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 45649790
     | history = 0 条（空）
 10. 输入字符 '1'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 456497901
     | history = 0 条（空）
 11. 输入字符 '2'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 4564979012
     | history = 0 条（空）
 12. 输入字符 '1'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 45649790121
     | history = 0 条（空）
 13. 输入字符 '3'                     → Home
     | screen = Home
     | status = 输入房间号，或去「找直播」挑一个
     | input  = 456497901213
     | history = 0 条（空）
 14. 输入框回车                        → Loading
     effects: LeavePlayer, FocusRoot, Resolve(456497901213)
     | screen = Loading
     | status = 解析直播间 456497901213 …
     | input  = 456497901213
 15. 后台：解析成功                      → Quality
     | screen = Quality
     | status = 解析完成，正在测连通…
     | input  = 456497901213
     | room = 主播杨树 · 全新3D僵尸毁灭工程（在线 3000+）
     |   >0  origin 原画  1920x1080@60  FLV  探测中…  -
     |    1  FULL_HD1 蓝光  1920x1080@30  HLS  探测中…  -
     |    2  SD2 标清  1280x720  FLV  探测中…  -
 16. 后台：测速完成                      → Quality
     | screen = Quality
     | status = 测速完成，选一档播放
     | input  = 456497901213
     | room = 主播杨树 · 全新3D僵尸毁灭工程（在线 3000+）
     |   >0  origin 原画  1920x1080@60  FLV  可用 200  1 ms
     |    1  FULL_HD1 蓝光  1920x1080@30  HLS  可用 200  1 ms
     |    2  SD2 标清  1280x720  FLV  可用 200  1 ms
 17. Esc                          → Home
     effects: LeavePlayer, CancelResolve, FocusInput
     | screen = Home
     | status = 测速完成，选一档播放
     | input  = 456497901213
     | history = 0 条（空）
 18. Tab 找直播                      → Discover
     effects: LeavePlayer, CancelResolve, FetchPage(4_101 offset=0), FocusRoot
     | screen = Discover
     | status = 拉取「聊天」…
     | input  = 456497901213
     | tabs = ▸聊天 音乐 游戏 二次元 舞蹈 文化 生活 运动
     | header = 聊天 · 加载中… · 人数 ↓
 19. 后台：返回一页（采用）                  → Discover
     | screen = Discover
     | status = 本页 2 个，当前共 2 个
     | input  = 456497901213
     | tabs = ▸聊天 音乐 游戏 二次元 舞蹈 文化 生活 运动
     | header = 聊天 · 2 个房间 · 人数 ↓
     |   >1  玫玫小张帝  到美之声  10000
     |    2  乱斗教授  上分教学  368
 20. Enter                        → Loading
     effects: SetInput(40132179559), LeavePlayer, FocusRoot, CancelDiscover, Resolve(40132179559)
     | screen = Loading
     | status = 解析直播间 40132179559 …
     | input  = 40132179559
 21. 后台：解析成功                      → Quality
     | screen = Quality
     | status = 解析完成，正在测连通…
     | input  = 40132179559
     | room = 主播杨树 · 全新3D僵尸毁灭工程（在线 3000+）
     |   >0  origin 原画  1920x1080@60  FLV  探测中…  -
     |    1  FULL_HD1 蓝光  1920x1080@30  HLS  探测中…  -
     |    2  SD2 标清  1280x720  FLV  探测中…  -
 22. 后台：测速完成                      → Quality
     | screen = Quality
     | status = 测速完成，选一档播放
     | input  = 40132179559
     | room = 主播杨树 · 全新3D僵尸毁灭工程（在线 3000+）
     |   >0  origin 原画  1920x1080@60  FLV  可用 200  1 ms
     |    1  FULL_HD1 蓝光  1920x1080@30  HLS  可用 200  1 ms
     |    2  SD2 标清  1280x720  FLV  可用 200  1 ms
 23. Enter                        → Quality
     effects: Play(origin 原画)
     | screen = Quality
     | status = 测速完成，选一档播放
     | input  = 40132179559
     | room = 主播杨树 · 全新3D僵尸毁灭工程（在线 3000+）
     |   >0  origin 原画  1920x1080@60  FLV  可用 200  1 ms
     |    1  FULL_HD1 蓝光  1920x1080@30  HLS  可用 200  1 ms
     |    2  SD2 标清  1280x720  FLV  可用 200  1 ms
 24. 视图：内嵌播放器已启动                  → Player
     | screen = Player
     | status = 内嵌播放 · origin 原画
     | input  = 40132179559

test page_model_tracks_every_screen ... ok
```
