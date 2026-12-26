// Copyright (c) OpenDST Contributors
// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial

//! End-to-end tests wiring `UiWidgetGraph`, `FontRegistry`, and `UiInputQueue`
//! into `entity_bridge.rs`, `TheFrontEnd`, `TheInput`, and unmodified official
//! Steam DST `scripts.zip` UI widgets (M4.3).

use std::sync::{Arc, Mutex};

use opendst_lua::{
    dispatch_ui_input, export_ui_draw_list, get_ui_bridge_handles, hit_test_ui,
    install_anim_sound_net, install_entity_bridge, install_server_env_with_bridge,
    DedicatedServerConfig, EntityStore, LuaError, LuaRuntime, PersistentStore, ScriptProvider,
    ServerRuntimeState, SimWorldBridge, UiDrawCmd, UiInputEvent, DST_UI_HEIGHT, DST_UI_WIDTH,
    KEY_BACKSPACE, KEY_ENTER,
};
use opendst_vfs::{DstInstallation, VirtualFs};
use opendst_world::map_grid::{Pathfinder, ServerMap};
use opendst_world::netvars::NetVarStore;
use opendst_world::world::ShardKind;

struct EmptyProvider;

impl ScriptProvider for EmptyProvider {
    fn read_script(&self, path: &str) -> Result<String, LuaError> {
        Err(LuaError::NotFound(path.to_string()))
    }

    fn file_exists(&self, path: &str) -> bool {
        let _ = path;
        false
    }
}

fn make_test_runtime(provider: Arc<dyn ScriptProvider>) -> LuaRuntime {
    let runtime = LuaRuntime::new(provider).expect("create LuaRuntime");
    let srv_cfg = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "M43_UI_TEST".to_string(),
        world_save_lua: "m43_ui.lua".to_string(),
        world_name: "M43-UI-Test".to_string(),
        seed: 43,
    };
    let entities = Arc::new(Mutex::new(EntityStore::new()));
    let map = Arc::new(Mutex::new(ServerMap::from_raw(0, 0, Vec::new())));
    let pathfinder = Arc::new(Mutex::new(Pathfinder::new()));
    let netvars = Arc::new(Mutex::new(NetVarStore::new()));
    let state = Arc::new(Mutex::new(ServerRuntimeState::from_config(&srv_cfg)));
    let persistent_store = PersistentStore::new();
    let bridge = SimWorldBridge::new(entities, map, pathfinder, netvars, state, persistent_store);

    let lua = runtime.lua();
    install_entity_bridge(lua, &bridge).expect("install entity bridge");
    install_anim_sound_net(lua, &bridge).expect("install anim/sound/net bridge");
    install_server_env_with_bridge(lua, &srv_cfg, &bridge).expect("install server env");

    lua.load(
        r#"
        Ents = {}
        function CreateEntity(name)
            local entity = TheSim:CreateEntity()
            local guid = entity:GetGUID()
            local inst = {
                entity = entity,
                GUID = guid,
                name = name or "",
                tags = {},
                components = {},
                IsValid = function(self) return self.entity:IsValid() end,
                AddTag = function(self, tag) self.entity:AddTag(tag); self.tags[tag] = true end,
                RemoveTag = function(self, tag) self.entity:RemoveTag(tag); self.tags[tag] = nil end,
                HasTag = function(self, tag) return self.entity:HasTag(tag) end,
                AddComponent = function(self, _name) end,
                RemoveComponent = function(self, _name) end,
                DoTaskInTime = function(self, _t, _fn) return { Cancel = function() end } end,
                DoPeriodicTask = function(self, _t, _fn) return { Cancel = function() end } end,
                ListenForEvent = function(self, _ev, _fn, _src) end,
                RemoveEventCallback = function(self, _ev, _fn, _src) end,
                PushEvent = function(self, ev, data) self.entity:PushEvent(ev, data) end,
                Remove = function(self) self.entity:Remove(); Ents[guid] = nil end,
                Hide = function(self) self.entity:Hide() end,
                Show = function(self) self.entity:Show() end,
            }
            Ents[guid] = inst
            return inst
        end
        "#,
    )
    .exec()
    .expect("install CreateEntity helper");

    runtime
}

#[test]
fn synthetic_widget_tree_lifecycle_hit_test_scissor_text_edit_and_cleanup() {
    let rt1 = make_test_runtime(Arc::new(EmptyProvider));
    let rt2 = make_test_runtime(Arc::new(EmptyProvider));
    let lua = rt1.lua();

    let (btn_a_guid, btn_b_guid, edit_guid, root_guid): (u32, u32, u32, u32) = lua
        .load(
            r#"
            FontManager:LoadFont("customfont", "fonts/customfont.zip")
            assert(FontManager:ResolveFont("CUSTOMFONT") == "fonts/customfont.zip")
            FontManager:UnloadFont("customfont")
            assert(FontManager:ResolveFont("customfont") == nil)
            FontManager:RegisterFont("uifont", "fonts/uifont_live.zip")

            TheFrontEnd:PushScreen("HudScreen")
            assert(TheFrontEnd:GetActiveScreen() == "HudScreen")
            local sw, sh = TheFrontEnd:GetScreenSize()
            assert(sw == 1280 and sh == 720)

            local root = CreateEntity("root")
            root.entity:AddUITransform()
            root.UITransform:SetHAnchor(0)
            root.UITransform:SetVAnchor(0)
            root.UITransform:SetScaleMode(2) -- SCALEMODE_PROPORTIONAL = 2
            root.UITransform:SetPosition(0, 0, 0)
            -- Widget-local DST Y-up scissor centered on root -> screen [500, 260, 280, 200].
            root.UITransform:SetScissor(-140, -100, 280, 200)

            local btnA = CreateEntity("btnA")
            btnA.entity:AddUITransform()
            btnA.entity:AddImageWidget()
            btnA.entity:SetParent(root.entity)
            btnA.UITransform:SetPosition(0, 0, 0)
            btnA.ImageWidget:SetTexture("images/ui.xml", "", "fallback_btn.tex")
            btnA.ImageWidget:SetSize(200, 100)
            btnA.ImageWidget:SetTint(1, 0.8, 0.6, 1)
            btnA.ImageWidget:SetUVScale(1, 1)
            btnA.ImageWidget:SetClickable(true)

            local btnB = CreateEntity("btnB")
            btnB.entity:AddUITransform()
            btnB.entity:AddImageWidget()
            btnB.entity:SetParent(root.entity)
            btnB.UITransform:SetPosition(10, 0, 0)
            btnB.ImageWidget:SetTexture("images/global.xml", "square.tex")
            btnB.ImageWidget:SetSize(200, 100)
            btnB.entity:SetClickable(true)

            -- Put btnA on top of btnB via MoveToFront.
            btnA.entity:MoveToFront()

            local badge = CreateEntity("badge")
            badge.entity:AddUITransform()
            badge.entity:AddUIAnim()
            badge.entity:SetParent(root.entity)
            badge.UIAnim:SetBank("status_health")
            badge.UIAnim:SetBuild("status_health")
            badge.UIAnim:PlayAnimation("idle", true)
            badge.UIAnim:PushAnimation("pulse", false)
            badge.UIAnim:SetPercent("idle", 0.5)
            badge.UIAnim:SetDeltaTimeMultiplier(1.5)
            badge.UIAnim:SetAddColour(0.1, 0.0, 0.0, 0.0)
            badge.UIAnim:SetFacing(2)
            badge.UIAnim:SetScale(1.2, 1.2, 1.0)
            badge.UIAnim:OverrideSymbol("heart", "alt_heart", "heart_01")
            badge.UIAnim:SetSize(64, 64)
            assert(badge.UIAnim:GetCurrentFacing() == 2)
            assert(badge.UIAnim:IsCurrentAnimation("idle"))
            assert(badge.UIAnim:IsDone() == false)

            local label = CreateEntity("label")
            label.entity:AddUITransform()
            label.entity:AddTextWidget()
            label.entity:SetParent(root.entity)
            label.TextWidget:SetFont("uifont")
            label.TextWidget:SetSize(30)
            label.TextWidget:SetString("OpenDST HUD")
            label.TextWidget:SetRegionSize(240, 40)
            label.TextWidget:EnableWordWrap(true)
            label.TextWidget:SetColour(1, 1, 0.5, 1)

            local edit = CreateEntity("chat_edit")
            edit.entity:AddUITransform()
            edit.entity:AddTextWidget()
            edit.entity:AddTextEditWidget()
            edit.entity:SetParent(root.entity)
            edit.TextWidget:SetFont("uifont")
            edit.TextEditWidget:SetTextLengthLimit(16)
            edit.TextEditWidget:SetEditing(true)
            assert(edit.TextEditWidget:IsEditing() == true)

            local hidden = CreateEntity("hidden")
            hidden.entity:AddUITransform()
            hidden.entity:AddImageWidget()
            hidden.entity:SetParent(root.entity)
            hidden.ImageWidget:SetSize(400, 400)
            hidden.entity:SetClickable(true)
            hidden.entity:Hide()

            _G.callback_log = {}
            _G.TheInput = TheInput or {}
            TheInput.OnMouseButton = function(self, button, down, x, y)
                -- Instance-method contract matching official scripts/input.lua;
                -- re-enter Rust graph queries inside callback to prove zero held locks.
                assert(self == TheInput)
                local hit = self:HitTest(1280, 720, x, y)
                local wc = TheFrontEnd:GetWidgetCount()
                table.insert(_G.callback_log, string.format("btn:%d:%s:%s:%d", button, tostring(down), tostring(hit), wc))
            end
            TheInput.OnMouseMove = function(self, x, y)
                assert(self == TheInput)
                table.insert(_G.callback_log, string.format("move:%.0f,%.0f", x, y))
            end
            -- Verify no double-dispatch to TheFrontEnd when TheInput defines the method.
            TheFrontEnd.OnMouseMove = function(self, x, y)
                error("TheFrontEnd.OnMouseMove must not be double-dispatched when TheInput:OnMouseMove exists")
            end

            _G._root = root
            _G._edit = edit
            _G._btnA = btnA
            _G._btnB = btnB
            return btnA.GUID, btnB.GUID, edit.GUID, root.GUID
            "#,
        )
        .eval()
        .expect("build synthetic UI widget tree");

    // Per-world isolation: rt2 must remain completely empty.
    let rt2_dl = export_ui_draw_list(rt2.lua(), DST_UI_WIDTH, DST_UI_HEIGHT).expect("rt2 draw list");
    assert!(rt2_dl.commands.is_empty(), "rt2 must not share rt1 widgets");

    // Draw list must contain ImageQuad (btnB, btnA), UiAnimQuad (badge), TextRun (label, edit) — hidden skipped.
    let dl = export_ui_draw_list(lua, DST_UI_WIDTH, DST_UI_HEIGHT).expect("export draw list");
    let img_count = dl
        .commands
        .iter()
        .filter(|c| matches!(c, UiDrawCmd::ImageQuad { .. }))
        .count();
    let txt_count = dl
        .commands
        .iter()
        .filter(|c| matches!(c, UiDrawCmd::TextRun { .. }))
        .count();
    let anim_count = dl
        .commands
        .iter()
        .filter(|c| matches!(c, UiDrawCmd::UiAnimQuad { .. }))
        .count();
    assert_eq!(img_count, 2, "hidden image must be excluded");
    assert_eq!(txt_count, 2);
    assert_eq!(anim_count, 1);

    // Verify fallback texture + font resolution + inherited scissor clipping.
    assert!(dl.commands.iter().any(|c| matches!(
        c,
        UiDrawCmd::ImageQuad { guid, texture, scissor: Some(sc), .. }
            if *guid == btn_a_guid && texture == "fallback_btn.tex" && (sc[2] - 280.0).abs() < 1e-3
    )));
    assert!(dl.commands.iter().any(|c| matches!(
        c,
        UiDrawCmd::TextRun { font_path: Some(fp), text, .. }
            if fp == "fonts/uifont_live.zip" && text == "OpenDST HUD"
    )));
    assert!(dl.commands.iter().any(|c| matches!(
        c,
        UiDrawCmd::UiAnimQuad { bank, build, anim, override_symbols, .. }
            if bank == "status_health" && build == "status_health" && anim == "idle" && override_symbols.len() == 1
    )));

    // Hit-test inside scissor hits btnA (moved to front); outside scissor hits nothing.
    assert_eq!(
        hit_test_ui(lua, DST_UI_WIDTH, DST_UI_HEIGHT, 640.0, 360.0).expect("hit inside"),
        Some(btn_a_guid)
    );
    assert_eq!(
        hit_test_ui(lua, DST_UI_WIDTH, DST_UI_HEIGHT, 200.0, 200.0).expect("hit outside scissor"),
        None
    );

    // Move btnB to front and verify hit-test flips to btnB.
    lua.load("_btnB.entity:MoveToFront()").exec().expect("move btnB front");
    assert_eq!(
        hit_test_ui(lua, DST_UI_WIDTH, DST_UI_HEIGHT, 640.0, 360.0).expect("hit btnB"),
        Some(btn_b_guid)
    );

    // Dispatch pointer + UTF-8 text edit + backspace + enter events into Lua callbacks.
    dispatch_ui_input(lua, UiInputEvent::MouseMove { x: 640.0, y: 360.0 }).expect("move");
    let clicked = dispatch_ui_input(
        lua,
        UiInputEvent::MouseButton {
            button: 1000,
            down: true,
            x: 640.0,
            y: 360.0,
        },
    )
    .expect("mouse down");
    assert_eq!(clicked, Some(btn_b_guid));

    dispatch_ui_input(lua, UiInputEvent::TextInput("Hi猫".to_string())).expect("text input");
    dispatch_ui_input(
        lua,
        UiInputEvent::Key {
            key: KEY_BACKSPACE,
            down: true,
        },
    )
    .expect("backspace");
    let (edited_str, log_len): (String, usize) = lua
        .load("return _edit.TextEditWidget:GetString(), #_G.callback_log")
        .eval()
        .expect("read edited string");
    assert_eq!(edited_str, "Hi");
    assert_eq!(log_len, 2, "expected move + button callbacks (no OnText handler -> Rust fallback)");

    // Enter ends editing and clears focus.
    dispatch_ui_input(
        lua,
        UiInputEvent::Key {
            key: KEY_ENTER,
            down: true,
        },
    )
    .expect("enter");
    let still_editing: bool = lua
        .load("return _edit.TextEditWidget:IsEditing()")
        .eval()
        .expect("check editing");
    assert!(!still_editing);

    // Verify draw list reflects updated text run.
    let dl2 = export_ui_draw_list(lua, DST_UI_WIDTH, DST_UI_HEIGHT).expect("draw list 2");
    assert!(dl2.commands.iter().any(|c| matches!(
        c,
        UiDrawCmd::TextRun { guid, text, .. } if *guid == edit_guid && text == "Hi"
    )));

    // Verify root entity removal cleans up entire UI subtree and focus.
    let handles = get_ui_bridge_handles(lua).expect("handles");
    assert!(handles.graph.lock().unwrap().contains(root_guid));
    lua.load("_root:Remove()").exec().expect("remove root");
    assert_eq!(handles.graph.lock().unwrap().len(), 0);
}

#[test]
fn official_steam_scripts_ui_widgets_e2e() {
    let Ok(install) = DstInstallation::discover() else {
        eprintln!("SKIP: Steam Don't Starve Together installation not found");
        return;
    };
    let vfs = Arc::new(VirtualFs::open(install).expect("open read-only Steam VFS"));
    let rt = make_test_runtime(vfs);
    let lua = rt.lua();

    // Minimal official DST globals required by unmodified scripts/widgets/*.lua & fonts.lua.
    lua.load(
        r#"
        BRANCH = "release"
        PLATFORM = "WIN32_STEAM"
        APP_REGION = "S"
        SCREEN_WIDTH = 1280
        SCREEN_HEIGHT = 720
        function IsSteamDeck() return false end
        function IsConsole() return false end
        function IsNotConsole() return true end
        function IsPS4() return false end
        function IsXB1() return false end
        function IsRail() return false end
        function GetTime() return 0 end
        function GetTimeReal() return 0 end
        function GetTick() return 0 end
        function GetTickTime() return 1 / 30 end
        function InGamePlay() return false end
        function TheSystemService() return nil end
        function softresolvefilepath(p) return p end
        function GetInventoryItemAtlas(tex) return "images/hud.xml" end
        function Profile() end
        Profile = {
            GetUseThreadedRenderer = function() return false end,
            GetMovementPredictionEnabled = function() return false end,
            GetIntegratedBackpack = function() return false end,
            GetHUDSize = function() return 5 end,
        }

        -- Minimal UTF-8 helpers matching DST string extensions.
        local function utf8_chars(s)
            local chars = {}
            local i = 1
            local n = #s
            while i <= n do
                local c = string.byte(s, i)
                local len = 1
                if c >= 240 then len = 4
                elseif c >= 224 then len = 3
                elseif c >= 192 then len = 2 end
                table.insert(chars, string.sub(s, i, i + len - 1))
                i = i + len
            end
            return chars
        end
        function string:utf8len() return #utf8_chars(self) end
        function string:utf8sub(i, j)
            local ch = utf8_chars(self)
            local n = #ch
            i = i or 1
            if i < 0 then i = n + i + 1 end
            j = j or n
            if j < 0 then j = n + j + 1 end
            if i < 1 then i = 1 end
            if j > n then j = n end
            if i > j then return "" end
            return table.concat(ch, "", i, j)
        end
        function string:utf8upper() return string.upper(self) end
        function string:utf8lower() return string.lower(self) end
        function string:find_last_of(chars)
            local idx = nil
            for i = 1, #self do
                if string.find(chars, string.sub(self, i, i), 1, true) then idx = i end
            end
            return idx
        end

        -- Minimal TheInput / TheFrontEnd runtime state consumed by official widgets.
        TheInput = TheInput or {}
        TheInput.IsControlPressed = function() return false end
        TheInput.ResolveVirtualControls = function(self, c) return c end
        TheInput.IsKeyDown = function() return false end
        TheInput.IsPasteKey = function() return false end
        TheInput.ControllerAttached = function() return false end
        TheInput.GetLocalizedControl = function() return "" end
        TheInput.GetHUDEntityUnderMouse = function() return nil end
        TheInput.GetScreenPosition = function() return Vector3(640, 360, 0) end
        TheInput.AddTextInputHandler = function() return { Remove = function() end } end
        TheInput.AddKeyHandler = function() return { Remove = function() end } end
        TheInput.AddControlHandler = function() return { Remove = function() end } end
        TheInput.AddMouseButtonHandler = function() return { Remove = function() end } end
        TheInput.AddMoveHandler = function() return { Remove = function() end } end
        TheInput.EnableDebugToggle = function() end
        TheInput.PlatformIsLinux = function() return false end

        TheFrontEnd.PlaySound = function() end
        TheFrontEnd.DoHoverSound = function() end
        TheFrontEnd.GetSound = function()
            return { PlaySound = function() end, KillSound = function() end }
        end
        TheFrontEnd.StartUpdatingWidget = function() end
        TheFrontEnd.StopUpdatingWidget = function() end
        TheFrontEnd.LockFocus = function() end
        TheFrontEnd.ClearFocus = function() end
        TheFrontEnd.IsControlsDisabled = function() return false end
        TheFrontEnd.GetFadeLevel = function() return 0 end
        TheFrontEnd.GetProportionalHUDScale = function() return 1 end
        TheFrontEnd.GetHUDScale = function() return 1 end
        TheFrontEnd.GetCraftingMenuScale = function() return 1 end
        TheFrontEnd.ShowScreen = function(self, screen) self:PushScreen(screen) end
        TheFrontEnd.tracking_mouse = true

        TheSim.SetUIRoot = function() end
        TheSim.GetScreenSize = function() return TheFrontEnd:GetScreenSize() end
        TheSim.GetUserPresetFiles = function() return {} end
        TheSim.ShouldPlayIntroMovie = function() return false end

        -- Require official DST foundation modules from unmodified Steam scripts.zip.
        function ValidateLineNumber() end
        function IsDebug() return false end
        function dprint() end
        function CheckVersion() return true end
        function ClickMouseoverSoundReduction() return 1 end
        require "class"
        require "constants"
        require "vector3"
        require "mathutil"
        require "util"
        require "tuning"
        require "strings"
        pcall(require, "recipes")
        require "fonts"

        -- Register all official DST FONTS into FontManager.
        for _, f in ipairs(FONTS) do
            FontManager:LoadFont(f.alias, f.filename)
        end

        -- Minimal widget.uianim component stub required by Widget._ctor.
        local original_create = CreateEntity
        CreateEntity = function(name)
            local inst = original_create(name)
            local orig_add = inst.AddComponent
            inst.AddComponent = function(self, cname)
                if cname == "uianim" then
                    self.components.uianim = {
                        MoveTo = function() end,
                        ScaleTo = function() end,
                        TintTo = function() end,
                        CancelMoveTo = function() end,
                        CancelScaleTo = function() end,
                        CancelTintTo = function() end,
                        UpdateWhilePaused = function() end,
                        OnUpdate = function() end,
                    }
                    return self.components.uianim
                end
                return orig_add(self, cname)
            end
            inst.DoStaticTaskInTime = function(self, _t, _fn) return { Cancel = function() end } end
            inst.DoStaticPeriodicTask = function(self, _t, _fn) return { Cancel = function() end } end
            inst.StartUpdatingComponent = function() end
            inst.StopUpdatingComponent = function() end
            inst.StartWallUpdatingComponent = function() end
            inst.StopWallUpdatingComponent = function() end
            inst.UpdateWhilePaused = function() end
            inst.RemoveAllEventCallbacks = function() end
            inst.StopAllTimers = function() end
            inst.StopUpdating = function() end
            inst.CancelAllPendingTasks = function() end
            inst.PushEvent = function(self, ev, data) self.entity:PushEvent(ev, data) end
            return inst
        end

        -- Stub wordpredictionwidget (uses platform IME/dictionary not needed here).
        package.loaded["widgets/wordpredictionwidget"] = Class(function(self)
            self.OnTextInput = function() return false end
            self.OnRawKey = function() return false end
            self.Show = function() end
            self.Hide = function() end
            self.Dismiss = function() end
            self.IsMouseOver = function() return false end
            self.SetWordPredictionWidget = function() end
        end)

        -- Stub translator before fonts.lua if not already loaded.
        LanguageTranslator = LanguageTranslator or { defaultlang = "en" }

        -- Ensure global color constants exist.
        NORMAL_TEXT_COLOUR = NORMAL_TEXT_COLOUR or { 1, 1, 1, 1 }
        HIGHLIGHT_COLOUR = HIGHLIGHT_COLOUR or { 1, 0.9, 0.4, 1 }
        UICOLOURS = UICOLOURS or {
            GOLD = { 0.85, 0.72, 0.45, 1 },
            GOLD_SELECTED = { 1, 0.9, 0.5, 1 },
            GOLD_CLICKABLE = { 0.9, 0.8, 0.5, 1 },
            GOLD_FOCUS = { 1, 0.95, 0.7, 1 },
            WHITE = { 1, 1, 1, 1 },
            BLACK = { 0, 0, 0, 1 },
            GREY = { 0.5, 0.5, 0.5, 1 },
        }
        "#,
    )
    .exec()
    .expect("bootstrap minimal official DST UI globals");

    // Load unmodified official DST widgets directly from Steam scripts.zip.
    let (play_btn_guid, chat_edit_guid, font_count): (u32, u32, usize) = lua
        .load(
            r#"
            local Widget = require "widgets/widget"
            local Image = require "widgets/image"
            local Text = require "widgets/text"
            local TextEdit = require "widgets/textedit"
            local UIAnim = require "widgets/uianim"
            local Button = require "widgets/button"
            local ImageButton = require "widgets/imagebutton"
            local Screen = require "widgets/screen"

            assert(Widget and Image and Text and TextEdit and UIAnim and Button and ImageButton and Screen)

            local screen = Screen("MainScreen")
            screen:SetHAnchor(ANCHOR_MIDDLE)
            screen:SetVAnchor(ANCHOR_MIDDLE)
            screen:SetScaleMode(SCALEMODE_PROPORTIONAL)
            TheFrontEnd:PushScreen(screen)

            -- Official background panel from images/global.xml (NO manual SetSize: verifies real XML+KTEX intrinsic dims!)
            local bg = screen:AddChild(Image("images/global.xml", "square.tex"))
            bg:SetPosition(0, 0, 0)
            local bg_w, bg_h = bg:GetSize()
            assert(bg_w > 0 and bg_h > 0, string.format("expected real intrinsic atlas size for square.tex, got %s x %s", tostring(bg_w), tostring(bg_h)))

            -- Official title Text widget using TITLEFONT
            local title = screen:AddChild(Text(TITLEFONT, 48, "Don't Starve Together"))
            title:SetPosition(0, 200, 0)

            -- Official Play ImageButton from images/ui.xml
            _G._play_clicks = 0
            local play_btn = screen:AddChild(ImageButton("images/ui.xml", "button_large.tex", "button_large_over.tex", "button_large_disabled.tex"))
            play_btn:SetText("Play")
            play_btn:SetPosition(0, 40, 0)
            play_btn.image:SetSize(220, 72)
            play_btn:SetOnClick(function()
                _G._play_clicks = _G._play_clicks + 1
            end)

            -- Official Character Select button
            local char_btn = screen:AddChild(ImageButton("images/global.xml", "square.tex"))
            char_btn:SetText("Character Select")
            char_btn:SetPosition(0, -60, 0)
            char_btn.image:SetSize(220, 60)

            -- Official HUD inventory / crafting / cookpot slot images from images/hud.xml
            local inv_slot = screen:AddChild(Image("images/hud.xml", "inv_slot.tex"))
            inv_slot:SetSize(64, 64)
            inv_slot:SetPosition(-240, -180, 0)

            local craft_slot = screen:AddChild(Image("images/hud.xml", "craft_slot.tex"))
            craft_slot:SetSize(64, 64)
            craft_slot:SetPosition(-160, -180, 0)

            local cookpot_slot = screen:AddChild(Image("images/hud.xml", "inv_slot_spoiled.tex"))
            cookpot_slot:SetSize(64, 64)
            cookpot_slot:SetPosition(-80, -180, 0)

            -- Official UIAnim badge (uses entity:AddAnimState() internally!)
            local health_badge = screen:AddChild(UIAnim())
            health_badge:SetPosition(200, 120, 0)
            health_badge:GetAnimState():SetBank("status_health")
            health_badge:GetAnimState():SetBuild("status_health")
            health_badge:GetAnimState():PlayAnimation("idle", true)
            health_badge:GetAnimState():OverrideSymbol("icon", "status_health", "icon")

            -- Official Chat TextEdit widget
            local chat_edit = screen:AddChild(TextEdit(CHATFONT, 24, ""))
            chat_edit:SetPosition(0, -180, 0)
            chat_edit:SetRegionSize(300, 36)
            chat_edit:SetForceEdit(true)

            -- Route mouse clicks through official scripts/input.lua instance-method contract.
            TheInput.OnMouseButton = function(self, button, down, x, y)
                assert(self == TheInput)
                local hit = self:HitTest(1280, 720, x, y)
                if hit and Ents[hit] and Ents[hit].widget then
                    local w = Ents[hit].widget
                    if w.parent and w.parent.OnControl then
                        w.parent:SetFocus()
                        w.parent:OnControl(CONTROL_ACCEPT, down)
                    elseif w.OnControl then
                        w:SetFocus()
                        w:OnControl(CONTROL_ACCEPT, down)
                    end
                end
            end

            -- Verify single authoritative text-editing path: when TheInput:OnText exists,
            -- Rust does NOT pre-mutate the buffer before Lua validation runs.
            _G._text_events = 0
            TheInput.OnText = function(self, text)
                assert(self == TheInput)
                _G._text_events = _G._text_events + 1
                assert(_G._chat_edit:GetString() == "", "Rust must not pre-mutate buffer before Lua TheInput:OnText")
                _G._chat_edit:OnTextInput(text)
            end

            _G._screen = screen
            _G._play_btn = play_btn
            _G._chat_edit = chat_edit
            return play_btn.image.inst.GUID, chat_edit.inst.GUID, #FONTS
            "#,
        )
        .eval()
        .expect("instantiate official unmodified Steam DST UI widgets");

    assert!(font_count >= 15, "expected official FONTS table entries");

    let dl = export_ui_draw_list(lua, DST_UI_WIDTH, DST_UI_HEIGHT).expect("export official draw list");
    let images: Vec<_> = dl
        .commands
        .iter()
        .filter_map(|c| match c {
            UiDrawCmd::ImageQuad { atlas, texture, .. } => Some((atlas.as_str(), texture.as_str())),
            _ => None,
        })
        .collect();
    let texts: Vec<_> = dl
        .commands
        .iter()
        .filter_map(|c| match c {
            UiDrawCmd::TextRun { font, font_path, text, .. } => {
                Some((font.as_str(), font_path.as_deref(), text.as_str()))
            }
            _ => None,
        })
        .collect();
    let anims: Vec<_> = dl
        .commands
        .iter()
        .filter_map(|c| match c {
            UiDrawCmd::UiAnimQuad { bank, build, anim, .. } => {
                Some((bank.as_str(), build.as_str(), anim.as_str()))
            }
            _ => None,
        })
        .collect();

    println!(
        "OFFICIAL_UI_DRAW_LIST total={} images={} texts={} anims={}",
        dl.commands.len(),
        images.len(),
        texts.len(),
        anims.len()
    );

    assert!(
        images.iter().any(|(a, _)| *a == "images/global.xml"),
        "expected images/global.xml quad, got {images:?}"
    );
    assert!(
        images.iter().any(|(a, _)| *a == "images/hud.xml"),
        "expected images/hud.xml quad, got {images:?}"
    );
    assert!(
        images.iter().any(|(a, _)| *a == "images/ui.xml"),
        "expected images/ui.xml quad, got {images:?}"
    );
    assert!(
        texts.iter().any(|(_, fp, t)| *t == "Don't Starve Together" && fp.is_some()),
        "expected resolved TITLEFONT TextRun, got {texts:?}"
    );
    assert!(
        anims.iter().any(|(bank, build, anim)| *bank == "status_health" && *build == "status_health" && *anim == "idle"),
        "expected official UIAnim (AnimState) UiAnimQuad, got {anims:?}"
    );

    // Hit-test & click the official Play ImageButton!
    // Play button is at logical (0, 40) with Middle anchor & Y-up -> screen (640, 320).
    let hit = hit_test_ui(lua, DST_UI_WIDTH, DST_UI_HEIGHT, 640.0, 320.0).expect("hit test Play");
    assert_eq!(hit, Some(play_btn_guid), "expected hit on official Play button image");

    dispatch_ui_input(
        lua,
        UiInputEvent::MouseButton {
            button: 1000,
            down: true,
            x: 640.0,
            y: 320.0,
        },
    )
    .expect("click down");
    dispatch_ui_input(
        lua,
        UiInputEvent::MouseButton {
            button: 1000,
            down: false,
            x: 640.0,
            y: 320.0,
        },
    )
    .expect("click up");

    let clicks: i64 = lua.load("return _G._play_clicks").eval().expect("read play clicks");
    assert_eq!(clicks, 1, "official ImageButton onclick must have fired once");

    // Focus the official Chat TextEdit (routes through TheFrontEnd:SetForceProcessTextInput).
    lua.load("_G._chat_edit:SetEditing(true)").exec().expect("focus official TextEdit");

    // Dispatch UTF-8 text + backspace into the official Chat TextEdit widget!
    dispatch_ui_input(lua, UiInputEvent::TextInput("你好DST".to_string())).expect("chat text");
    dispatch_ui_input(
        lua,
        UiInputEvent::Key {
            key: KEY_BACKSPACE,
            down: true,
        },
    )
    .expect("chat backspace");

    let (chat_str, text_events): (String, i64) = lua
        .load("return _G._chat_edit:GetString(), _G._text_events")
        .eval()
        .expect("read official TextEdit string");
    assert_eq!(chat_str, "你好DS");
    assert_eq!(text_events, 1, "official TheInput:OnText must fire once");

    let dl_after = export_ui_draw_list(lua, DST_UI_WIDTH, DST_UI_HEIGHT).expect("draw list after");
    assert!(dl_after.commands.iter().any(|c| matches!(
        c,
        UiDrawCmd::TextRun { guid, text, .. } if *guid == chat_edit_guid && text == "你好DS"
    )));

    // Kill official Screen and confirm entire retained UI subtree is cleaned up.
    lua.load("_G._screen:Kill()").exec().expect("kill official screen");
    let handles = get_ui_bridge_handles(lua).expect("handles");
    assert_eq!(handles.graph.lock().unwrap().len(), 0);
}

#[test]
fn shared_router_enter_commits_official_text_edit_and_blocks_stale_handles() {
    let install = match DstInstallation::discover() {
        Ok(i) => i,
        Err(_) => return,
    };
    let vfs = Arc::new(VirtualFs::open(install).expect("open vfs"));
    let rt = make_test_runtime(vfs);
    let lua = rt.lua();

    // Use shared production client router & globals (zero test-local TheInput/TheFrontEnd monkey-patches!).
    opendst_lua::install_shared_client_ui_router(lua).expect("install shared router");
    lua.load(
        r#"
        function ValidateLineNumber() end
        function IsDebug() return false end
        function dprint() end
        function CheckVersion() return true end
        require "class"
        require "constants"
        require "vector3"
        require "mathutil"
        require "util"
        require "tuning"
        require "strings"
        pcall(require, "recipes")
        require "fonts"
        package.loaded["widgets/wordpredictionwidget"] = Class(function(self)
            self.OnTextInput = function() return false end
            self.OnRawKey = function() return false end
            self.Show = function() end
            self.Hide = function() end
            self.Dismiss = function() end
            self.IsMouseOver = function() return false end
            self.SetWordPredictionWidget = function() end
        end)
        local orig_create = CreateEntity
        CreateEntity = function(name)
            local inst = orig_create(name)
            local oa = inst.AddComponent
            inst.AddComponent = function(self, c)
                if c == "uianim" then
                    self.components.uianim = { MoveTo = function() end, ScaleTo = function() end, TintTo = function() end, CancelMoveTo = function() end, CancelScaleTo = function() end, CancelTintTo = function() end, UpdateWhilePaused = function() end, OnUpdate = function() end }
                    return self.components.uianim
                end
                return oa(self, c)
            end
            inst.DoStaticTaskInTime = function() return { Cancel = function() end } end
            inst.DoStaticPeriodicTask = function() return { Cancel = function() end } end
            inst.StartUpdatingComponent = function() end
            inst.StopUpdatingComponent = function() end
            inst.StartWallUpdatingComponent = function() end
            inst.StopWallUpdatingComponent = function() end
            inst.UpdateWhilePaused = function() end
            inst.RemoveAllEventCallbacks = function() end
            inst.StopAllTimers = function() end
            inst.StopUpdating = function() end
            inst.CancelAllPendingTasks = function() end
            return inst
        end
        "#,
    )
    .exec()
    .expect("bootstrap globals");

    opendst_lua::install_shared_client_ui_router(lua).expect("install shared router");

    lua.load(
        r#"
        local Screen = require "widgets/screen"
        local TextEdit = require "widgets/textedit"
        local Image = require "widgets/image"
        local Text = require "widgets/text"
        local UIAnim = require "widgets/uianim"
        local screen = Screen("Test")
        TheFrontEnd:PushScreen(screen)
        local te = screen:AddChild(TextEdit(CHATFONT, 24, ""))
        te:SetForceEdit(true)
        rawset(_G, "_commits", 0)
        rawset(_G, "_committed", "")
        te.OnTextEntered = function(s)
            rawset(_G, "_commits", rawget(_G, "_commits") + 1)
            rawset(_G, "_committed", s)
        end
        te:SetEditing(true)
        rawset(_G, "_te", te)

        -- Stale handle test across ALL 5 widget components (P1-05).
        local stale_e = CreateEntity("stale")
        stale_e.entity:AddUITransform()
        stale_e.entity:AddImageWidget()
        stale_e.entity:AddTextWidget()
        stale_e.entity:AddTextEditWidget()
        stale_e.entity:AddUIAnim()
        rawset(_G, "_stale_e", stale_e)
        "#,
    )
    .exec()
    .expect("setup TextEdit");

    let handles = get_ui_bridge_handles(lua).expect("handles");
    let focused_after_set_editing = handles.graph.lock().unwrap().focused_text_edit;
    println!("DIAG focused_after_set_editing={focused_after_set_editing:?}");

    opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::TextInput("你好DST".to_string())).expect("text");
    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::Key { key: KEY_BACKSPACE, down }).expect("bs");
    }
    opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::TextInput("!".to_string())).expect("excl");
    let f_before_enter = handles.graph.lock().unwrap().focused_text_edit;
    let (ed_before, acc_before, ca_val): (bool, bool, i64) = lua
        .load("return _G._te.editing == true, _G._te.enable_accept_control == true, CONTROL_ACCEPT or -1")
        .eval()
        .expect("diag");
    println!("DIAG before_enter: focused={f_before_enter:?} editing={ed_before} enable_accept={acc_before} CONTROL_ACCEPT={ca_val}");

    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::Key { key: KEY_ENTER, down }).expect("enter");
    }
    let (commits, committed, live): (i64, String, String) = lua
        .load("return rawget(_G, '_commits'), rawget(_G, '_committed'), _G._te:GetString()")
        .eval()
        .expect("read");
    println!("DIAG after_enter: commits={commits} committed={committed:?} live={live:?}");

    // Stale handle resurrection check across ALL 5 Add* entry points AND setters (P2-04).
    lua.load(
        r#"
        local s = rawget(_G, "_stale_e")
        local g = s.GUID
        s:Remove()
        s.UITransform:SetPosition(10, 20, 0)
        s.ImageWidget:SetTexture("images/ui.xml", "bg_plain.tex")
        s.TextWidget:SetString("resurrected?")
        s.TextEditWidget:SetEditing(true)
        s.UIAnim:PlayAnimation("effigy_idle", true)
        s.entity:AddUITransform()
        s.entity:AddImageWidget()
        s.entity:AddTextWidget()
        s.entity:AddTextEditWidget()
        s.entity:AddUIAnim()
        rawset(_G, "_stale_guid", g)
        "#,
    )
    .exec()
    .expect("call stale setters and Add* methods");
    let stale_guid: u32 = lua.load("return rawget(_G, '_stale_guid')").eval().unwrap();
    assert!(handles.graph.lock().unwrap().get(stale_guid).is_none(), "stale handle must NOT resurrect any of the 5 components");
    assert_eq!(commits, 1);
    assert_eq!(committed, "你好DS!");

    // Exact Panel 1->2->3 mirror: play_btn click + hidden/shown TextEdit + SetRegionSize!
    lua.load(
        r#"
        local Screen = require "widgets/screen"
        local ImageButton = require "widgets/imagebutton"
        local TextEdit = require "widgets/textedit"
        local s2 = Screen("Mirror")
        s2:SetHAnchor(ANCHOR_MIDDLE)
        s2:SetVAnchor(ANCHOR_MIDDLE)
        s2:SetScaleMode(SCALEMODE_NONE)
        TheFrontEnd:PushScreen(s2)
        local btn = s2:AddChild(ImageButton("images/ui.xml", "button_large.tex", "button_large_over.tex", "button_large_disabled.tex"))
        btn:SetPosition(-105, 10, 0)
        btn.image:SetSize(250, 82)
        local te2 = s2:AddChild(TextEdit(CHATFONT, 30, ""))
        te2:SetPosition(0, -10, 0)
        te2:SetRegionSize(480, 56)
        te2:SetColour(0.98, 0.95, 0.80, 1)
        te2:SetForceEdit(true)
        te2:Hide()
        rawset(_G, "_m_clicks", 0)
        rawset(_G, "_m_commits", 0)
        rawset(_G, "_m_text", "")
        btn:SetOnClick(function() rawset(_G, "_m_clicks", rawget(_G, "_m_clicks") + 1) end)
        te2.OnTextEntered = function(str)
            rawset(_G, "_m_commits", rawget(_G, "_m_commits") + 1)
            rawset(_G, "_m_text", str)
        end
        rawset(_G, "_m_btn", btn)
        rawset(_G, "_m_te2", te2)
        "#,
    )
    .exec()
    .expect("mirror setup");
    opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::MouseMove { x: 295.0, y: 215.0 }).expect("mv");
    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::MouseButton { button: 1000, down, x: 295.0, y: 215.0 }).expect("clk");
    }
    lua.load("_G._m_btn:Hide(); _G._m_te2:Show(); _G._m_te2:SetEditing(true)").exec().expect("prep p3");
    let f2 = handles.graph.lock().unwrap().focused_text_edit;
    let d2: (bool, bool, bool, i64, String) = lua
        .load("return _G._m_te2.editing == true, _G._m_te2.enable_accept_control == true, _G._m_te2:IsEnabled() == true, rawget(_G, 'CONTROL_ACCEPT') or -1, tostring(_G._m_te2.inst.TextEditWidget)")
        .eval()
        .expect("d2");
    opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::TextInput("你好DST".to_string())).expect("t");
    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::Key { key: KEY_BACKSPACE, down }).expect("bs");
    }
    opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::TextInput("!".to_string())).expect("ex");
    let f2_pre_enter = handles.graph.lock().unwrap().focused_text_edit;
    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_viewport(lua, 800.0, 450.0, UiInputEvent::Key { key: KEY_ENTER, down }).expect("en");
    }
    let (mc, mt, mb, mcl): (i64, String, String, i64) = lua
        .load("return rawget(_G, '_m_commits'), rawget(_G, '_m_text'), _G._m_te2:GetString(), rawget(_G, '_m_clicks')")
        .eval()
        .expect("mr");
    assert!(mc == 1 && mt == "你好DS!" && mcl == 1, "MIRROR FAILED: f2={f2:?} f2_pre_enter={f2_pre_enter:?} d2={d2:?} mc={mc} mt={mt:?} mb={mb:?} mcl={mcl}");

    // P2-03 regression: editor A gain -> editor B gain -> A release -> B RETAINS focus!
    let (b_guid, after_a_rel): (u32, Option<u32>) = {
        lua.load(
            r#"
            local Screen = require "widgets/screen"
            local TextEdit = require "widgets/textedit"
            local scr = Screen("FocusHandoff")
            TheFrontEnd:PushScreen(scr)
            local edA = scr:AddChild(TextEdit(CHATFONT, 24, ""))
            local edB = scr:AddChild(TextEdit(CHATFONT, 24, ""))
            edA:SetForceEdit(true)
            edB:SetForceEdit(true)
            TheFrontEnd:SetForceProcessTextInput(true, edA)
            TheFrontEnd:SetForceProcessTextInput(true, edB)
            TheFrontEnd:SetForceProcessTextInput(false, edA)
            rawset(_G, "_handoff_scr", scr)
            return edB.inst.GUID
            "#,
        )
        .eval::<u32>()
        .map(|g| (g, handles.graph.lock().unwrap().focused_text_edit))
        .expect("focus handoff")
    };
    assert_eq!(after_a_rel, Some(b_guid), "releasing A must NOT clear focus owned by B");
    assert!(opendst_lua::query_ui_capture_state(lua).captures_keyboard);

    // P1-02 regression: non-forced TextEdit (force_edit == false) still reports captures_keyboard == true.
    let (non_forced_cap, cursor_xy, cursor_idx, hit_idx): (bool, (f64, f64), i64, i64) = lua
        .load(
            r#"
            TheFrontEnd:SetForceProcessTextInput(false, nil)
            local TextEdit = require "widgets/textedit"
            local scr = rawget(_G, "_handoff_scr")
            local nf = scr:AddChild(TextEdit(CHATFONT, 24, "hello\nworld"))
            nf:SetForceEdit(false)
            nf:SetEditing(true)
            nf.inst.TextEditWidget:SetEditCursorPos(5)
            local cx, cy = nf.inst.TextWidget:GetCursorPoint()
            local cpos = nf.inst.TextEditWidget:GetCursorPos()
            local hit = nf.inst.TextWidget:GetCursorAtLocalPoint(cx, cy)
            return nf.editing == true, {cx, cy}, cpos, hit
            "#,
        )
        .eval::<(bool, Vec<f64>, i64, i64)>()
        .map(|(ed, v, cp, hi)| (ed, (v[0], v[1]), cp, hi))
        .expect("non-forced TextEdit + cursor metrics");
    assert!(non_forced_cap);
    assert!(opendst_lua::query_ui_capture_state(lua).captures_keyboard, "non-forced editing TextEdit MUST capture keyboard");
    assert_eq!(cursor_idx, 5);
    assert!(cursor_xy.0.is_finite() && cursor_xy.1.is_finite() && cursor_xy.0 > 0.0, "GetCursorPoint must return local (x, y), got {cursor_xy:?}");
    assert_eq!(hit_idx, 5, "GetCursorAtLocalPoint(GetCursorPoint()) should round-trip char index");

    // P2-2 regression: Escape cancels BOTH force_edit == false AND force_edit == true editors via CONTROL_CANCEL (30).
    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_outcome(lua, 800.0, 450.0, UiInputEvent::Key { key: opendst_lua::KEY_ESCAPE, down }).expect("esc non-forced");
    }
    let (nf_still_editing, nf_cap): (bool, bool) = (
        lua.load("return _G._handoff_scr and (function() for _, c in pairs(_G._handoff_scr.children) do if c.editing then return true end end return false end)()").eval().unwrap(),
        opendst_lua::query_ui_capture_state(lua).captures_keyboard,
    );
    assert!(!nf_still_editing && !nf_cap, "Escape must cancel non-forced TextEdit (editing={nf_still_editing}, cap={nf_cap})");

    lua.load(
        r#"
        local Screen = require "widgets/screen"
        local TextEdit = require "widgets/textedit"
        local scr = Screen("R4Verify")
        scr:SetHAnchor(ANCHOR_MIDDLE)
        scr:SetVAnchor(ANCHOR_MIDDLE)
        scr:SetScaleMode(SCALEMODE_NONE)
        TheFrontEnd:PushScreen(scr)
        local forced_ed = scr:AddChild(TextEdit(CHATFONT, 24, "abc"))
        forced_ed:SetForceEdit(true)
        forced_ed:SetEditing(true)
        rawset(_G, "_r4_forced_ed", forced_ed)
        rawset(_G, "_r4_scr", scr)
        "#,
    ).exec().expect("setup forced esc");
    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_outcome(lua, 800.0, 450.0, UiInputEvent::Key { key: opendst_lua::KEY_ESCAPE, down }).expect("esc forced");
    }
    let forced_ed_active: bool = lua.load("return _G._r4_forced_ed.editing == true").eval().unwrap();
    assert!(!forced_ed_active && !opendst_lua::query_ui_capture_state(lua).captures_keyboard, "Escape must cancel forced TextEdit");

    // P1-1 regression: CONTROL_PRIMARY crafting-pin-style button observes TheFrontEnd.isprimary == true once!
    lua.load(
        r#"
        local Widget = require "widgets/widget"
        local Image = require "widgets/image"
        local scr = rawget(_G, "_r4_scr")
        local pin = scr:AddChild(Widget("CraftingPin"))
        pin:SetPosition(0, 0, 0)
        local bg = pin:AddChild(Image("images/ui.xml", "bg_plain.tex"))
        bg:SetSize(120, 60)
        rawset(_G, "_r4_pin_calls", 0)
        rawset(_G, "_r4_pin_isprimary", false)
        pin.OnControl = function(self, control, down)
            if not down and control == (rawget(_G, "CONTROL_ACCEPT") or 29) then
                rawset(_G, "_r4_pin_calls", rawget(_G, "_r4_pin_calls") + 1)
                rawset(_G, "_r4_pin_isprimary", TheFrontEnd.isprimary == true)
                return true
            end
            return false
        end
        local orig_fe_oc = TheFrontEnd.OnControl
        TheFrontEnd.OnControl = function(self, control, down)
            self.isprimary = (control == (rawget(_G, "CONTROL_PRIMARY") or 0))
            local mapped = (control == (rawget(_G, "CONTROL_PRIMARY") or 0)) and (rawget(_G, "CONTROL_ACCEPT") or 29) or control
            local hit = false
            if pin.focus and pin:OnControl(mapped, down) then
                hit = true
            elseif (control == 31 or control == 32) and down then
                hit = true
            elseif type(orig_fe_oc) == "function" then
                hit = orig_fe_oc(self, control, down)
            end
            self.isprimary = false
            return hit
        end
        -- Re-wrap OnControl consumption spy for the test override (matching official frontend.lua order).
        TheFrontEnd._opendst_oc_wrapped = false
        rawset(_G, "_r4_pin", pin)
        "#,
    ).exec().expect("setup crafting pin");
    opendst_lua::install_shared_client_ui_router(lua).expect("rewrap oc spy");
    opendst_lua::dispatch_ui_input_with_outcome(lua, 800.0, 450.0, UiInputEvent::MouseMove { x: 400.0, y: 225.0 }).expect("hover pin");
    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_outcome(lua, 800.0, 450.0, UiInputEvent::MouseButton { button: 1000, down, x: 400.0, y: 225.0 }).expect("click pin");
    }
    let (pin_calls, pin_isprimary): (i64, bool) = lua.load("return rawget(_G, '_r4_pin_calls'), rawget(_G, '_r4_pin_isprimary')").eval().unwrap();
    assert!(pin_calls == 1 && pin_isprimary, "crafting pin must fire exactly once via CONTROL_PRIMARY with TheFrontEnd.isprimary==true (calls={pin_calls}, isprimary={pin_isprimary})");

    // P2-1 regression: scroll event with NO pointer hit (captures_pointer == false) still reports consumed == true!
    opendst_lua::dispatch_ui_input_with_outcome(lua, 800.0, 450.0, UiInputEvent::MouseMove { x: 5.0, y: 5.0 }).expect("move off ui");
    let scroll_out = opendst_lua::dispatch_ui_input_with_outcome(lua, 800.0, 450.0, UiInputEvent::Scroll { delta_y: 1.0 }).expect("scroll miss");
    assert!(!scroll_out.capture_before.captures_pointer && scroll_out.consumed, "consumed scroll with no pointer hit must set consumed=true ({scroll_out:?})");

    // R5 P2 regression: left-clicking empty space (target == nil) dispatches CONTROL_PRIMARY through
    // TheFrontEnd:OnControl so an unfocused forced TextEdit is dismissed in BOTH Lua and native state (frontend.lua:427-429).
    lua.load(
        r#"
        local ed = rawget(_G, "_r4_forced_ed")
        ed:SetPosition(0, 0, 0)
        ed:SetRegionSize(160, 40)
        ed:SetForceEdit(true)
        ed:SetEditing(true)
        if ed.focus then ed:ClearFocus() end
        "#,
    )
    .exec()
    .expect("arm forced editor for outside click");
    assert!(opendst_lua::query_ui_capture_state(lua).captures_keyboard, "forced editor must capture keyboard before outside click");
    opendst_lua::dispatch_ui_input_with_outcome(lua, 800.0, 450.0, UiInputEvent::MouseMove { x: 5.0, y: 5.0 }).expect("move to empty space");
    for down in [true, false] {
        opendst_lua::dispatch_ui_input_with_outcome(lua, 800.0, 450.0, UiInputEvent::MouseButton { button: 1000, down, x: 5.0, y: 5.0 }).expect("outside click");
    }
    let (outside_still_editing, outside_cap): (bool, bool) = (
        lua.load("return _G._r4_forced_ed.editing == true").eval().unwrap(),
        opendst_lua::query_ui_capture_state(lua).captures_keyboard,
    );
    assert!(
        !outside_still_editing && !outside_cap,
        "clicking empty space must dismiss unfocused forced TextEdit in Lua and native state (editing={outside_still_editing}, cap={outside_cap})"
    );
}
