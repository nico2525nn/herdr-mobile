# UI design refresh (M3 Expressive)

Base: `844c992` (v2.5.4). Device: Medium_Phone_API_37.0, private `ui-design` Herdr
session + daemon :8801 (never the live session). `before/` is the base build,
`after/` this branch, `compare/` side-by-side. The `failed` status cannot be
produced by the Herdr TUI backend, so it is not shown on device.

## Direction

- One palette family: Catppuccin Mocha/Latte neutrals + lavender accent, the same
  family as the Herdr TUI status colours.
- The terminal owns its screen: chrome derives from the terminal scheme.
- M3 Expressive: expressive motion, 8-step shapes, segmented lists, short nav bar,
  loading indicator, shape-morphing buttons, connected toggle buttons.
- Subtraction: no new screens, settings or features; removed the chevron,
  dividers, hairline grids and per-theme special cases.

## Light status dots

Catppuccin Latte's yellow, green and overlay0 are below WCAG's 3:1 non-text
minimum when used as a 10–14 dp dot on the light page, card and chip. The
Light `working`, `idle` and `unknown` tokens are darkened; `StatusDot` is their
only consumer, so the change is dot-only and the Dark values stay TUI-exact.

| status | TUI Latte | dot on light | contrast (page) |
|---|---|---:|---:|
| working | `#DF8E1D` | `#B26A00` | 2.29 → 3.71 |
| idle | `#40A02B` | `#2F7D1F` | 2.93 → 4.52 |
| unknown | `#9CA0B0` | `#6E7285` | 2.28 → 4.17 |

`HerdrColorsContrastTest` checks both schemes on the page, card and chip.

## Before / after

### home-dark

Herdr 配色（Mocha）へ。紫系 M3 標準ニュートラルを廃止、chevron を削除し drag handle 1 つに。ドットはタイトル行に、パスは等幅。

![home-dark](images/ui-redesign/compare/home-dark.png)

### settings-dark

SegmentedListItem の分割グループ。区切り線→2dp の間隔。タイトル位置が Home と一致。

![settings-dark](images/ui-redesign/compare/settings-dark.png)

### settings-dark-lower

スイッチ行は行全体がトグル（Switch ロール）。ON でも「選択」扱いにしない。

![settings-dark-lower](images/ui-redesign/compare/settings-dark-lower.png)

### home-light

Latte 系ライト。カードがページより明るい紙面に。primary #3F51C7 で AA。

![home-light](images/ui-redesign/compare/home-light.png)

### settings-light

ライトでも同じ segmented 構造。

![settings-light](images/ui-redesign/compare/settings-light.png)

### home-midnight

カード/チップの罫線の入れ子を廃止。ページは #000、コンテナだけ一段上の極暗色。

![home-midnight](images/ui-redesign/compare/home-midnight.png)

### settings-midnight

Midnight で消えていたグループ境界がタイルの塗りで見える。

![settings-midnight](images/ui-redesign/compare/settings-midnight.png)

### home-dynamic

Dynamic color ON でも構造・タイポ・形状は共通。色だけ壁紙由来。

![home-dynamic](images/ui-redesign/compare/home-dynamic.png)

### terminal-dark

クロームがターミナル配色から導出され、ステータスバー下まで一枚の面に。選択チップのみ面を持つ。

![terminal-dark](images/ui-redesign/compare/terminal-dark.png)

### terminal-light

Light アプリ × 黒ターミナルの「淡い枠に黒い塊」を解消。

![terminal-light](images/ui-redesign/compare/terminal-light.png)

### terminal-midnight

キーの罫線グリッドを廃止し塗りのキャップに。ラベルは等幅。

![terminal-midnight](images/ui-redesign/compare/terminal-midnight.png)

### terminal-cjk

CJK 欄をキーと同じ塗りの「幅広キー」に。

![terminal-cjk](images/ui-redesign/compare/terminal-cjk.png)

### terminal-blocked-ctrl

ラッチ中の CTRL は塗り＋角を詰めた形でも状態を示す。

![terminal-blocked-ctrl](images/ui-redesign/compare/terminal-blocked-ctrl.png)

### terminal-working

working/done のドットと Emphasized の選択ラベル。

![terminal-working](images/ui-redesign/compare/terminal-working.png)

### terminal-linkdown

再接続行の黒帯（ハードコード）を廃止、行もターミナル背景。

![terminal-linkdown](images/ui-redesign/compare/terminal-linkdown.png)

### home-reconnecting

保持中スナップショットは強調を下げ「最新ではない」ことを示す。LoadingIndicator。

![home-reconnecting](images/ui-redesign/compare/home-reconnecting.png)

### home-offline

本文位置をタイトル直下に統一、Retry は押下で形がモーフ。

![home-offline](images/ui-redesign/compare/home-offline.png)

### home-empty

（変化小）見出しのみ。ナビは常時ラベル表示。

![home-empty](images/ui-redesign/compare/home-empty.png)

### dialog-create

テーマのみ変化（ダイアログ面・FAB）。

![dialog-create](images/ui-redesign/compare/dialog-create.png)

### menu-tab

メニュー面の角丸を large に。

![menu-tab](images/ui-redesign/compare/menu-tab.png)

### dialog-rename

テーマのみ変化。

![dialog-rename](images/ui-redesign/compare/dialog-rename.png)

### dialog-close

破壊的な Close を error 色に。Terminal 側の文言も統一。

![dialog-close](images/ui-redesign/compare/dialog-close.png)

### dialog-theme

選択ダイアログは行全体が radio。

![dialog-theme](images/ui-redesign/compare/dialog-theme.png)

### largetext-home

150% でも崩れず。

![largetext-home](images/ui-redesign/compare/largetext-home.png)

### largetext-terminal

キーラベルが「HO…」「CT…」と省略されず縮小して収まる。

![largetext-terminal](images/ui-redesign/compare/largetext-terminal.png)

### largetext-settings

値が行の中央に揃う。

![largetext-settings](images/ui-redesign/compare/largetext-settings.png)

## After only

![Light terminal scheme](images/ui-redesign/after/terminal-light-solarized.png)

Solarized Light: the chrome follows the terminal, not the app theme.

![Tokyo Night](images/ui-redesign/after/terminal-light-tokyonight.png)

Tokyo Night (the default terminal scheme) inside a Light app.

![Terminal menu](images/ui-redesign/after/menu-tab-terminal-dark.png)

![Terminal rename](images/ui-redesign/after/dialog-rename-terminal-dark.png)

Menus and dialogs on the Terminal screen sit one step above the terminal background.
