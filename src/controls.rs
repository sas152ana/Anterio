use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, HashSet};
use winit::keyboard::KeyCode;

use crate::i18n::{tr, Language};

pub const CONTROLS_SETTINGS_PATH: &str = "settings/controls_settings.json";

/// Контексты активности действий (битовая маска для проверки конфликтов).
pub const CTX_ADVENTURE: u32 = 1 << 0;
pub const CTX_CREATIVE_NAV: u32 = 1 << 1;
pub const CTX_TOOL_SELECT: u32 = 1 << 2;
pub const CTX_TOOL_WALL_BOX_ROOM: u32 = 1 << 3;
pub const CTX_TOOL_STRIP: u32 = 1 << 4;
pub const CTX_TOOL_CUBE: u32 = 1 << 5;
pub const CTX_TOOL_CUT: u32 = 1 << 6;
pub const CTX_TOOL_SLICE: u32 = 1 << 7;
pub const CTX_TOOL_DOOR: u32 = 1 << 8;
pub const CTX_TOOL_PORTAL: u32 = 1 << 9;
pub const CTX_COLOR_PICKER: u32 = 1 << 10;
pub const CTX_CINECAM: u32 = 1 << 11;
pub const CTX_SUN: u32 = 1 << 12;
pub const CTX_TOOL_POLYHEDRON: u32 = 1 << 13;

pub const CTX_ANGLE_TOOLS: u32 = CTX_TOOL_WALL_BOX_ROOM
    | CTX_TOOL_STRIP
    | CTX_TOOL_CUBE
    | CTX_TOOL_CUT
    | CTX_TOOL_SLICE
    | CTX_TOOL_PORTAL
    | CTX_TOOL_POLYHEDRON;

pub const CTX_ALL_TOOLS: u32 = CTX_TOOL_SELECT
    | CTX_TOOL_WALL_BOX_ROOM
    | CTX_TOOL_STRIP
    | CTX_TOOL_CUBE
    | CTX_TOOL_CUT
    | CTX_TOOL_SLICE
    | CTX_TOOL_DOOR
    | CTX_TOOL_PORTAL
    | CTX_TOOL_POLYHEDRON;

pub const CTX_CREATIVE_ALL: u32 = CTX_CREATIVE_NAV | CTX_ALL_TOOLS;
pub const CTX_3D_MOVEMENT: u32 = CTX_ADVENTURE | CTX_CREATIVE_ALL | CTX_CINECAM | CTX_SUN;
pub const CTX_SUBSPACE_SWITCH: u32 = CTX_CREATIVE_ALL | CTX_CINECAM | CTX_SUN;
pub const CTX_GLOBAL: u32 = 0xFFFF_FFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindKey {
    Key(KeyCode),
    CtrlAny,
    ShiftAny,
    AltAny,
}

impl BindKey {
    pub fn is_modifier_key(&self) -> bool {
        matches!(
            self,
            BindKey::CtrlAny
                | BindKey::ShiftAny
                | BindKey::AltAny
                | BindKey::Key(
                    KeyCode::ControlLeft
                        | KeyCode::ControlRight
                        | KeyCode::ShiftLeft
                        | KeyCode::ShiftRight
                        | KeyCode::AltLeft
                        | KeyCode::AltRight
                )
        )
    }

    pub fn can_toggle_lr(&self) -> bool {
        self.is_modifier_key()
    }

    pub fn toggle_lr(&self) -> Self {
        match self {
            BindKey::CtrlAny => BindKey::Key(KeyCode::ControlLeft),
            BindKey::Key(KeyCode::ControlLeft | KeyCode::ControlRight) => BindKey::CtrlAny,
            BindKey::ShiftAny => BindKey::Key(KeyCode::ShiftLeft),
            BindKey::Key(KeyCode::ShiftLeft | KeyCode::ShiftRight) => BindKey::ShiftAny,
            BindKey::AltAny => BindKey::Key(KeyCode::AltLeft),
            BindKey::Key(KeyCode::AltLeft | KeyCode::AltRight) => BindKey::AltAny,
            _ => *self,
        }
    }

    #[inline]
    pub fn matches_key(&self, key: KeyCode) -> bool {
        match self {
            BindKey::Key(k) => *k == key,
            BindKey::CtrlAny => matches!(key, KeyCode::ControlLeft | KeyCode::ControlRight),
            BindKey::ShiftAny => matches!(key, KeyCode::ShiftLeft | KeyCode::ShiftRight),
            BindKey::AltAny => matches!(key, KeyCode::AltLeft | KeyCode::AltRight),
        }
    }

    #[inline]
    pub fn is_pressed(&self, keys: &HashSet<KeyCode>) -> bool {
        match self {
            BindKey::Key(k) => keys.contains(k),
            BindKey::CtrlAny => {
                keys.contains(&KeyCode::ControlLeft) || keys.contains(&KeyCode::ControlRight)
            }
            BindKey::ShiftAny => {
                keys.contains(&KeyCode::ShiftLeft) || keys.contains(&KeyCode::ShiftRight)
            }
            BindKey::AltAny => {
                keys.contains(&KeyCode::AltLeft) || keys.contains(&KeyCode::AltRight)
            }
        }
    }

    #[inline]
    pub fn overlaps_with(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        matches!(
            (self, other),
            (
                BindKey::CtrlAny,
                BindKey::Key(KeyCode::ControlLeft | KeyCode::ControlRight)
            ) | (
                BindKey::Key(KeyCode::ControlLeft | KeyCode::ControlRight),
                BindKey::CtrlAny
            ) | (
                BindKey::ShiftAny,
                BindKey::Key(KeyCode::ShiftLeft | KeyCode::ShiftRight)
            ) | (
                BindKey::Key(KeyCode::ShiftLeft | KeyCode::ShiftRight),
                BindKey::ShiftAny
            ) | (
                BindKey::AltAny,
                BindKey::Key(KeyCode::AltLeft | KeyCode::AltRight)
            ) | (
                BindKey::Key(KeyCode::AltLeft | KeyCode::AltRight),
                BindKey::AltAny
            )
        )
    }

    pub fn to_canonical_str(&self) -> &'static str {
        match self {
            BindKey::CtrlAny => "CtrlAny",
            BindKey::ShiftAny => "ShiftAny",
            BindKey::AltAny => "AltAny",
            BindKey::Key(k) => keycode_to_str(*k),
        }
    }

    pub fn from_canonical_str(s: &str) -> Option<Self> {
        match s.trim() {
            "CtrlAny" => Some(BindKey::CtrlAny),
            "ShiftAny" => Some(BindKey::ShiftAny),
            "AltAny" => Some(BindKey::AltAny),
            other => str_to_keycode(other).map(BindKey::Key),
        }
    }

    pub fn display_name(&self, lang: Language) -> &'static str {
        match self {
            BindKey::CtrlAny => "Ctrl (L/R)",
            BindKey::ShiftAny => "Shift (L/R)",
            BindKey::AltAny => "Alt (L/R)",
            BindKey::Key(k) => keycode_display_name(*k, lang),
        }
    }

    pub fn short_name(&self, lang: Language) -> &'static str {
        match self {
            BindKey::CtrlAny => "Ctrl",
            BindKey::ShiftAny => "Shift",
            BindKey::AltAny => "Alt",
            BindKey::Key(k) => keycode_display_name(*k, lang),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyBind {
    pub key: BindKey,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyBind {
    pub const fn solo(key: KeyCode) -> Self {
        Self {
            key: BindKey::Key(key),
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    pub const fn chord(key: KeyCode, ctrl: bool, shift: bool, alt: bool) -> Self {
        Self {
            key: BindKey::Key(key),
            ctrl,
            shift,
            alt,
        }
    }

    pub const fn any_ctrl() -> Self {
        Self {
            key: BindKey::CtrlAny,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    pub const fn any_shift() -> Self {
        Self {
            key: BindKey::ShiftAny,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    pub const fn any_alt() -> Self {
        Self {
            key: BindKey::AltAny,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    #[inline]
    pub fn has_mods(&self) -> bool {
        self.ctrl || self.shift || self.alt
    }

    #[inline]
    pub fn mod_count(&self) -> u8 {
        self.ctrl as u8 + self.shift as u8 + self.alt as u8
    }

    #[inline]
    pub fn matches_chord(&self, key: KeyCode, ctrl: bool, shift: bool, alt: bool) -> bool {
        self.key.matches_key(key) && self.ctrl == ctrl && self.shift == shift && self.alt == alt
    }

    #[inline]
    pub fn is_held(&self, keys: &HashSet<KeyCode>, ctrl: bool, shift: bool, alt: bool) -> bool {
        self.key.is_pressed(keys)
            && (!self.ctrl || ctrl)
            && (!self.shift || shift)
            && (!self.alt || alt)
    }

    pub fn display_string(&self, lang: Language) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        parts.push(self.key.display_name(lang));
        parts.join("+")
    }

    pub fn short_display(&self, lang: Language) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        parts.push(self.key.short_name(lang));
        parts.join("+")
    }

    pub fn to_repr_string(&self) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        parts.push(self.key.to_canonical_str());
        parts.join("+")
    }

    pub fn from_repr_string(s: &str) -> Option<Self> {
        let tokens: Vec<&str> = s.split('+').map(|t| t.trim()).filter(|t| !t.is_empty()).collect();
        if tokens.is_empty() {
            return None;
        }
        let key = BindKey::from_canonical_str(tokens.last().copied()?)?;
        let mut ctrl = false;
        let mut shift = false;
        let mut alt = false;
        for &tok in &tokens[..tokens.len() - 1] {
            match tok.to_ascii_lowercase().as_str() {
                "ctrl" => ctrl = true,
                "shift" => shift = true,
                "alt" => alt = true,
                _ => return None,
            }
        }
        Some(Self {
            key,
            ctrl,
            shift,
            alt,
        })
    }
}

impl Serialize for KeyBind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_repr_string())
    }
}

impl<'de> Deserialize<'de> for KeyBind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        KeyBind::from_repr_string(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("Unknown key binding: {s}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionCategory {
    All,
    Movement,
    Modifiers,
    CreativeTools,
    CreativeEdit,
    ColorPicker,
    CineCam,
    SunEditor,
    Subspaces,
    System,
}

impl ActionCategory {
    pub const TABS: [ActionCategory; 10] = [
        ActionCategory::All,
        ActionCategory::Movement,
        ActionCategory::Modifiers,
        ActionCategory::CreativeTools,
        ActionCategory::CreativeEdit,
        ActionCategory::ColorPicker,
        ActionCategory::CineCam,
        ActionCategory::SunEditor,
        ActionCategory::Subspaces,
        ActionCategory::System,
    ];

    pub fn i18n_key(&self) -> &'static str {
        match self {
            ActionCategory::All => "CTRL_CAT_ALL",
            ActionCategory::Movement => "CTRL_CAT_MOVE",
            ActionCategory::Modifiers => "CTRL_CAT_MODS",
            ActionCategory::CreativeTools => "CTRL_CAT_TOOLS",
            ActionCategory::CreativeEdit => "CTRL_CAT_EDIT",
            ActionCategory::ColorPicker => "CTRL_CAT_PALETTE",
            ActionCategory::CineCam => "CTRL_CAT_CINE",
            ActionCategory::SunEditor => "CTRL_CAT_SUN",
            ActionCategory::Subspaces => "CTRL_CAT_SUBSPACES",
            ActionCategory::System => "CTRL_CAT_SYSTEM",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ActionId {
    // Movement
    MoveForward,
    MoveBackward,
    MoveLeft,
    MoveRight,
    MoveUpJump,
    MoveDownCrouch,
    Sprint,

    // Modifiers
    ModFineSnap,
    ModLargeStep,
    ModAltAction,
    ModMultiSelect,

    // Creative Tools & Modes
    ToolWall,
    ToolBox,
    ToolRoom,
    ToolStrip,
    ToolCube,
    ToolCut,
    ToolSlice,
    ToolDoorCreator,
    ToolPortal,
    ToolPolyhedron,
    ToggleResizeMode,
    ToggleFreeRotate,
    EnterCineCam,
    ToggleSunEditor,
    OpenColorOrPortal,
    Eyedropper,

    // Creative Editing & Tool-Specific
    Undo,
    Redo,
    Copy,
    CutToClipboard,
    Paste,
    DeleteSelection,
    SelectSwitchAxis,
    SelectRotate,
    SelectResetRotation,
    SelectMirror,
    SelectGroup,
    SelectMerge,
    ManipUp,
    ManipDown,
    ManipLeft,
    ManipRight,
    DoorFlipState,
    BuildCycleAxis,
    StripUndoPoint,
    StripExtrudeConfirm,
    SliceToggleOrient,
    DoorToggleType,
    DoorConfirmCreate,
    PortalCycleAxis,
    ToggleToolAngle,
    CutToggleShape,

    // Color Picker & UV
    CpApply,
    CpUvUp,
    CpUvDown,
    CpUvLeft,
    CpUvRight,
    CpUvScaleUp,
    CpUvScaleDown,
    CpUvScaleLeft,
    CpUvScaleRight,
    CpUvRotCw,
    CpUvRotCcw,
    CpUvToggleRotateMode,
    CpUvFlipH,
    CpUvFlipV,
    CpDeleteTex,

    // CineCam
    CineAddOrEdit,
    CineDelete,
    CineMenu,
    CineToggleLoop,
    CinePreview,
    CineCycleFps,
    CineTogglePlayers,
    CineRenderVideo,
    CineSelectAll,
    CineDurUp,
    CineDurDown,
    CineTensionInc,
    CineTensionDec,
    CineEaseInc,
    CineEaseDec,
    CineReorderLeft,
    CineReorderRight,

    // Sun Editor
    SunTimeUp,
    SunTimeDown,
    SunRotLeft,
    SunRotRight,
    SunSpeedUp,
    SunSpeedDown,
    SunApply,

    // Subspaces
    Subspace0,
    Subspace1,
    Subspace2,
    Subspace3,
    Subspace4,
    Subspace5,
    Subspace6,
    Subspace7,
    Subspace8,
    Subspace9,

    // System
    PauseOrCancel,
    ToggleCreativeMode,
    ToggleCameraView,
    ToggleFullscreen,
    ToggleProfiler,
    QuickSave,
}

impl ActionId {
    pub const ALL: &'static [ActionId] = &[
        // Movement
        ActionId::MoveForward,
        ActionId::MoveBackward,
        ActionId::MoveLeft,
        ActionId::MoveRight,
        ActionId::MoveUpJump,
        ActionId::MoveDownCrouch,
        ActionId::Sprint,
        // Modifiers
        ActionId::ModFineSnap,
        ActionId::ModLargeStep,
        ActionId::ModAltAction,
        ActionId::ModMultiSelect,
        // Creative Tools
        ActionId::ToolWall,
        ActionId::ToolBox,
        ActionId::ToolRoom,
        ActionId::ToolStrip,
        ActionId::ToolCube,
        ActionId::ToolCut,
        ActionId::ToolSlice,
        ActionId::ToolPolyhedron,
        ActionId::ToolPortal,
        ActionId::ToolDoorCreator,
        ActionId::ToggleResizeMode,
        ActionId::ToggleFreeRotate,
        ActionId::EnterCineCam,
        ActionId::ToggleSunEditor,
        ActionId::OpenColorOrPortal,
        ActionId::Eyedropper,
        // Creative Edit
        ActionId::Undo,
        ActionId::Redo,
        ActionId::Copy,
        ActionId::CutToClipboard,
        ActionId::Paste,
        ActionId::DeleteSelection,
        ActionId::SelectSwitchAxis,
        ActionId::SelectRotate,
        ActionId::SelectResetRotation,
        ActionId::SelectMirror,
        ActionId::SelectGroup,
        ActionId::SelectMerge,
        ActionId::ManipUp,
        ActionId::ManipDown,
        ActionId::ManipLeft,
        ActionId::ManipRight,
        ActionId::DoorFlipState,
        ActionId::BuildCycleAxis,
        ActionId::StripUndoPoint,
        ActionId::StripExtrudeConfirm,
        ActionId::SliceToggleOrient,
        ActionId::DoorToggleType,
        ActionId::DoorConfirmCreate,
        ActionId::PortalCycleAxis,
        ActionId::ToggleToolAngle,
        ActionId::CutToggleShape,
        // ColorPicker
        ActionId::CpApply,
        ActionId::CpUvUp,
        ActionId::CpUvDown,
        ActionId::CpUvLeft,
        ActionId::CpUvRight,
        ActionId::CpUvScaleUp,
        ActionId::CpUvScaleDown,
        ActionId::CpUvScaleLeft,
        ActionId::CpUvScaleRight,
        ActionId::CpUvRotCw,
        ActionId::CpUvRotCcw,
        ActionId::CpUvToggleRotateMode,
        ActionId::CpUvFlipH,
        ActionId::CpUvFlipV,
        ActionId::CpDeleteTex,
        // CineCam
        ActionId::CineAddOrEdit,
        ActionId::CineDelete,
        ActionId::CineMenu,
        ActionId::CineToggleLoop,
        ActionId::CinePreview,
        ActionId::CineCycleFps,
        ActionId::CineTogglePlayers,
        ActionId::CineRenderVideo,
        ActionId::CineSelectAll,
        ActionId::CineDurUp,
        ActionId::CineDurDown,
        ActionId::CineTensionInc,
        ActionId::CineTensionDec,
        ActionId::CineEaseInc,
        ActionId::CineEaseDec,
        ActionId::CineReorderLeft,
        ActionId::CineReorderRight,
        // Sun Editor
        ActionId::SunTimeUp,
        ActionId::SunTimeDown,
        ActionId::SunRotLeft,
        ActionId::SunRotRight,
        ActionId::SunSpeedUp,
        ActionId::SunSpeedDown,
        ActionId::SunApply,
        // Subspaces
        ActionId::Subspace0,
        ActionId::Subspace1,
        ActionId::Subspace2,
        ActionId::Subspace3,
        ActionId::Subspace4,
        ActionId::Subspace5,
        ActionId::Subspace6,
        ActionId::Subspace7,
        ActionId::Subspace8,
        ActionId::Subspace9,
        // System
        ActionId::PauseOrCancel,
        ActionId::ToggleCreativeMode,
        ActionId::ToggleCameraView,
        ActionId::ToggleFullscreen,
        ActionId::QuickSave,
    ];

    pub const SUBSPACES: [ActionId; 10] = [
        ActionId::Subspace0,
        ActionId::Subspace1,
        ActionId::Subspace2,
        ActionId::Subspace3,
        ActionId::Subspace4,
        ActionId::Subspace5,
        ActionId::Subspace6,
        ActionId::Subspace7,
        ActionId::Subspace8,
        ActionId::Subspace9,
    ];

    pub fn category(&self) -> ActionCategory {
        use ActionCategory as C;
        use ActionId as A;
        match self {
            A::MoveForward
            | A::MoveBackward
            | A::MoveLeft
            | A::MoveRight
            | A::MoveUpJump
            | A::MoveDownCrouch
            | A::Sprint => C::Movement,
            A::ModFineSnap | A::ModLargeStep | A::ModAltAction | A::ModMultiSelect => C::Modifiers,
            A::ToolWall
            | A::ToolBox
            | A::ToolRoom
            | A::ToolStrip
            | A::ToolCube
            | A::ToolCut
            | A::ToolSlice
            | A::ToolDoorCreator
            | A::ToolPortal
            | A::ToolPolyhedron
            | A::ToggleResizeMode
            | A::ToggleFreeRotate
            | A::EnterCineCam
            | A::ToggleSunEditor
            | A::OpenColorOrPortal
            | A::Eyedropper => C::CreativeTools,
            A::Undo
            | A::Redo
            | A::Copy
            | A::CutToClipboard
            | A::Paste
            | A::DeleteSelection
            | A::SelectSwitchAxis
            | A::SelectRotate
            | A::SelectResetRotation
            | A::SelectMirror
            | A::SelectGroup
            | A::SelectMerge
            | A::ManipUp
            | A::ManipDown
            | A::ManipLeft
            | A::ManipRight
            | A::DoorFlipState
            | A::BuildCycleAxis
            | A::StripUndoPoint
            | A::StripExtrudeConfirm
            | A::SliceToggleOrient
            | A::DoorToggleType
            | A::DoorConfirmCreate
            | A::PortalCycleAxis
            | A::ToggleToolAngle
            | A::CutToggleShape => C::CreativeEdit,
            A::CpApply
            | A::CpUvUp
            | A::CpUvDown
            | A::CpUvLeft
            | A::CpUvRight
            | A::CpUvScaleUp
            | A::CpUvScaleDown
            | A::CpUvScaleLeft
            | A::CpUvScaleRight
            | A::CpUvRotCw
            | A::CpUvRotCcw
            | A::CpUvToggleRotateMode
            | A::CpUvFlipH
            | A::CpUvFlipV
            | A::CpDeleteTex => C::ColorPicker,
            A::CineAddOrEdit
            | A::CineDelete
            | A::CineMenu
            | A::CineToggleLoop
            | A::CinePreview
            | A::CineCycleFps
            | A::CineTogglePlayers
            | A::CineRenderVideo
            | A::CineSelectAll
            | A::CineDurUp
            | A::CineDurDown
            | A::CineTensionInc
            | A::CineTensionDec
            | A::CineEaseInc
            | A::CineEaseDec
            | A::CineReorderLeft
            | A::CineReorderRight => C::CineCam,
            A::SunTimeUp
            | A::SunTimeDown
            | A::SunRotLeft
            | A::SunRotRight
            | A::SunSpeedUp
            | A::SunSpeedDown
            | A::SunApply => C::SunEditor,
            A::Subspace0
            | A::Subspace1
            | A::Subspace2
            | A::Subspace3
            | A::Subspace4
            | A::Subspace5
            | A::Subspace6
            | A::Subspace7
            | A::Subspace8
            | A::Subspace9 => C::Subspaces,
            A::PauseOrCancel
            | A::ToggleCreativeMode
            | A::ToggleCameraView
            | A::ToggleFullscreen
            | A::ToggleProfiler
            | A::QuickSave => C::System,
        }
    }

    pub fn context_mask(&self) -> u32 {
        use ActionId as A;
        match self {
            A::MoveForward
            | A::MoveBackward
            | A::MoveLeft
            | A::MoveRight
            | A::MoveUpJump
            | A::MoveDownCrouch => CTX_3D_MOVEMENT,
            A::Sprint => CTX_ADVENTURE,

            A::ModFineSnap => CTX_CREATIVE_ALL | CTX_COLOR_PICKER | CTX_CINECAM | CTX_SUN,
            A::ModLargeStep => CTX_CREATIVE_ALL | CTX_COLOR_PICKER | CTX_CINECAM,
            A::ModAltAction => CTX_CREATIVE_ALL,
            A::ModMultiSelect => CTX_TOOL_SELECT | CTX_CINECAM,

            A::ToolWall
            | A::ToolBox
            | A::ToolRoom
            | A::ToolStrip
            | A::ToolCube
            | A::ToolCut
            | A::ToolSlice
            | A::ToolDoorCreator
            | A::ToolPortal
            | A::ToolPolyhedron
            | A::ToggleResizeMode
            | A::ToggleFreeRotate
            | A::EnterCineCam
            | A::Copy
            | A::CutToClipboard
            | A::Paste
            | A::DeleteSelection => CTX_CREATIVE_ALL,

            A::ToggleSunEditor => CTX_CREATIVE_ALL | CTX_SUN,
            A::OpenColorOrPortal => CTX_CREATIVE_ALL | CTX_CINECAM | CTX_COLOR_PICKER,
            A::Eyedropper => CTX_CREATIVE_ALL | CTX_CINECAM,

            A::Undo | A::Redo => CTX_CREATIVE_ALL | CTX_COLOR_PICKER | CTX_CINECAM,

            A::SelectSwitchAxis
            | A::SelectRotate
            | A::SelectResetRotation
            | A::SelectMirror
            | A::SelectGroup
            | A::SelectMerge
            | A::ManipUp
            | A::ManipDown
            | A::ManipLeft
            | A::ManipRight => CTX_TOOL_SELECT,

            A::DoorFlipState => CTX_TOOL_SELECT | CTX_TOOL_DOOR,
            A::BuildCycleAxis => CTX_TOOL_WALL_BOX_ROOM | CTX_TOOL_POLYHEDRON,
            A::StripUndoPoint | A::StripExtrudeConfirm => CTX_TOOL_STRIP,
            A::SliceToggleOrient => CTX_TOOL_SLICE,
            A::DoorToggleType | A::DoorConfirmCreate => CTX_TOOL_DOOR,
            A::PortalCycleAxis => CTX_TOOL_PORTAL,
            A::ToggleToolAngle => CTX_ANGLE_TOOLS,
            A::CutToggleShape => CTX_TOOL_CUT,

            A::CpApply
            | A::CpUvUp
            | A::CpUvDown
            | A::CpUvLeft
            | A::CpUvRight
            | A::CpUvScaleUp
            | A::CpUvScaleDown
            | A::CpUvScaleLeft
            | A::CpUvScaleRight
            | A::CpUvRotCw
            | A::CpUvRotCcw
            | A::CpUvToggleRotateMode
            | A::CpUvFlipH
            | A::CpUvFlipV
            | A::CpDeleteTex => CTX_COLOR_PICKER,

            A::CineAddOrEdit
            | A::CineDelete
            | A::CineMenu
            | A::CineToggleLoop
            | A::CinePreview
            | A::CineCycleFps
            | A::CineTogglePlayers
            | A::CineRenderVideo
            | A::CineSelectAll
            | A::CineDurUp
            | A::CineDurDown
            | A::CineTensionInc
            | A::CineTensionDec
            | A::CineEaseInc
            | A::CineEaseDec
            | A::CineReorderLeft
            | A::CineReorderRight => CTX_CINECAM,

            A::SunTimeUp
            | A::SunTimeDown
            | A::SunRotLeft
            | A::SunRotRight
            | A::SunSpeedUp
            | A::SunSpeedDown
            | A::SunApply => CTX_SUN,

            A::Subspace0
            | A::Subspace1
            | A::Subspace2
            | A::Subspace3
            | A::Subspace4
            | A::Subspace5
            | A::Subspace6
            | A::Subspace7
            | A::Subspace8
            | A::Subspace9 => CTX_SUBSPACE_SWITCH,

            A::PauseOrCancel => CTX_3D_MOVEMENT | CTX_COLOR_PICKER,
            A::ToggleCreativeMode => CTX_ADVENTURE | CTX_CREATIVE_ALL | CTX_CINECAM,
            A::ToggleCameraView => CTX_ADVENTURE | CTX_CREATIVE_ALL,
            A::ToggleFullscreen | A::ToggleProfiler => CTX_GLOBAL,
            A::QuickSave => CTX_CREATIVE_ALL | CTX_CINECAM,
        }
    }

    pub fn is_modifier_action(&self) -> bool {
        matches!(
            self,
            ActionId::Sprint
                | ActionId::ModFineSnap
                | ActionId::ModLargeStep
                | ActionId::ModAltAction
                | ActionId::ModMultiSelect
        )
    }

    /// Действия, которые должны привязываться к одиночной клавише (без требуемых модификаторов),
    /// чтобы их можно было удерживать совместно с модификаторами шага/спринта.
    pub fn is_solo_only(&self) -> bool {
        self.is_modifier_action()
            || matches!(
                self,
                ActionId::MoveForward
                    | ActionId::MoveBackward
                    | ActionId::MoveLeft
                    | ActionId::MoveRight
                    | ActionId::MoveUpJump
                    | ActionId::MoveDownCrouch
            )
    }

    pub fn is_optional(&self) -> bool {
        false
    }

    pub fn default_bind(&self) -> KeyBind {
        use ActionId as A;
        use KeyCode as K;
        match self {
            A::MoveForward => KeyBind::solo(K::KeyW),
            A::MoveBackward => KeyBind::solo(K::KeyS),
            A::MoveLeft => KeyBind::solo(K::KeyA),
            A::MoveRight => KeyBind::solo(K::KeyD),
            A::MoveUpJump => KeyBind::solo(K::Space),
            A::MoveDownCrouch => KeyBind::solo(K::ShiftLeft),
            A::Sprint => KeyBind::any_ctrl(),

            A::ModFineSnap => KeyBind::any_ctrl(),
            A::ModLargeStep => KeyBind::any_shift(),
            A::ModAltAction => KeyBind::any_alt(),
            A::ModMultiSelect => KeyBind::any_ctrl(),

            A::ToolWall => KeyBind::solo(K::Digit1),
            A::ToolBox => KeyBind::solo(K::Digit2),
            A::ToolRoom => KeyBind::solo(K::Digit3),
            A::ToolStrip => KeyBind::solo(K::Digit4),
            A::ToolCube => KeyBind::solo(K::Digit5),
            A::ToolCut => KeyBind::solo(K::Digit6),
            A::ToolSlice => KeyBind::solo(K::Digit7),
            A::ToolDoorCreator => KeyBind::solo(K::KeyT),
            A::ToolPortal => KeyBind::solo(K::Digit9),
            A::ToolPolyhedron => KeyBind::solo(K::Digit8),
            A::ToggleResizeMode => KeyBind::solo(K::KeyE),
            A::ToggleFreeRotate => KeyBind::chord(K::KeyT, true, false, false),
            A::EnterCineCam => KeyBind::solo(K::KeyC),
            A::ToggleSunEditor => KeyBind::chord(K::KeyE, true, false, false),
            A::OpenColorOrPortal => KeyBind::solo(K::KeyX),
            A::Eyedropper => KeyBind::chord(K::KeyX, false, false, true),

            A::Undo => KeyBind::chord(K::KeyZ, true, false, false),
            A::Redo => KeyBind::chord(K::KeyY, true, false, false),
            A::Copy => KeyBind::chord(K::KeyC, true, false, false),
            A::CutToClipboard => KeyBind::chord(K::KeyX, true, false, false),
            A::Paste => KeyBind::chord(K::KeyV, true, false, false),
            A::DeleteSelection => KeyBind::solo(K::Delete),
            A::SelectSwitchAxis => KeyBind::solo(K::KeyQ),
            A::SelectRotate => KeyBind::solo(K::KeyR),
            A::SelectResetRotation => KeyBind::chord(K::KeyR, true, false, false),
            A::SelectMirror => KeyBind::solo(K::KeyF),
            A::SelectGroup => KeyBind::solo(K::KeyG),
            A::SelectMerge => KeyBind::chord(K::KeyM, true, false, false),
            A::ManipUp => KeyBind::solo(K::ArrowUp),
            A::ManipDown => KeyBind::solo(K::ArrowDown),
            A::ManipLeft => KeyBind::solo(K::ArrowLeft),
            A::ManipRight => KeyBind::solo(K::ArrowRight),
            A::DoorFlipState => KeyBind::chord(K::KeyT, false, false, true),
            A::BuildCycleAxis => KeyBind::solo(K::KeyQ),
            A::StripUndoPoint => KeyBind::solo(K::Backspace),
            A::StripExtrudeConfirm => KeyBind::solo(K::Enter),
            A::SliceToggleOrient => KeyBind::solo(K::KeyQ),
            A::DoorToggleType => KeyBind::solo(K::KeyQ),
            A::DoorConfirmCreate => KeyBind::solo(K::Enter),
            A::PortalCycleAxis => KeyBind::solo(K::KeyQ),
            A::ToggleToolAngle => KeyBind::chord(K::KeyT, false, false, true),
            A::CutToggleShape => KeyBind::solo(K::KeyQ),

            A::CpApply => KeyBind::solo(K::Enter),
            A::CpUvUp => KeyBind::solo(K::KeyW),
            A::CpUvDown => KeyBind::solo(K::KeyS),
            A::CpUvLeft => KeyBind::solo(K::KeyA),
            A::CpUvRight => KeyBind::solo(K::KeyD),
            A::CpUvScaleUp => KeyBind::solo(K::ArrowUp),
            A::CpUvScaleDown => KeyBind::solo(K::ArrowDown),
            A::CpUvScaleLeft => KeyBind::solo(K::ArrowLeft),
            A::CpUvScaleRight => KeyBind::solo(K::ArrowRight),
            A::CpUvRotCw => KeyBind::solo(K::KeyR),
            A::CpUvRotCcw => KeyBind::chord(K::KeyR, true, false, false),
            A::CpUvToggleRotateMode => KeyBind::chord(K::KeyT, true, false, false),
            A::CpUvFlipH => KeyBind::solo(K::KeyF),
            A::CpUvFlipV => KeyBind::chord(K::KeyF, true, false, false),
            A::CpDeleteTex => KeyBind::solo(K::Delete),

            A::CineAddOrEdit => KeyBind::solo(K::Enter),
            A::CineDelete => KeyBind::solo(K::Delete),
            A::CineMenu => KeyBind::solo(K::KeyM),
            A::CineToggleLoop => KeyBind::solo(K::KeyL),
            A::CinePreview => KeyBind::solo(K::KeyP),
            A::CineCycleFps => KeyBind::solo(K::KeyF),
            A::CineTogglePlayers => KeyBind::solo(K::KeyU),
            A::CineRenderVideo => KeyBind::solo(K::KeyC),
            A::CineSelectAll => KeyBind::chord(K::KeyA, true, false, false),
            A::CineDurUp => KeyBind::solo(K::ArrowUp),
            A::CineDurDown => KeyBind::solo(K::ArrowDown),
            A::CineTensionInc => KeyBind::chord(K::ArrowLeft, true, false, false),
            A::CineTensionDec => KeyBind::chord(K::ArrowRight, true, false, false),
            A::CineEaseInc => KeyBind::chord(K::ArrowUp, true, false, false),
            A::CineEaseDec => KeyBind::chord(K::ArrowDown, true, false, false),
            A::CineReorderLeft => KeyBind::chord(K::ArrowLeft, false, true, false),
            A::CineReorderRight => KeyBind::chord(K::ArrowRight, false, true, false),

            A::SunTimeUp => KeyBind::solo(K::ArrowUp),
            A::SunTimeDown => KeyBind::solo(K::ArrowDown),
            A::SunRotLeft => KeyBind::solo(K::ArrowLeft),
            A::SunRotRight => KeyBind::solo(K::ArrowRight),
            A::SunSpeedUp => KeyBind::chord(K::ArrowUp, true, false, false),
            A::SunSpeedDown => KeyBind::chord(K::ArrowDown, true, false, false),
            A::SunApply => KeyBind::solo(K::Enter),

            A::Subspace0 => KeyBind::chord(K::Digit0, false, false, true),
            A::Subspace1 => KeyBind::chord(K::Digit1, false, false, true),
            A::Subspace2 => KeyBind::chord(K::Digit2, false, false, true),
            A::Subspace3 => KeyBind::chord(K::Digit3, false, false, true),
            A::Subspace4 => KeyBind::chord(K::Digit4, false, false, true),
            A::Subspace5 => KeyBind::chord(K::Digit5, false, false, true),
            A::Subspace6 => KeyBind::chord(K::Digit6, false, false, true),
            A::Subspace7 => KeyBind::chord(K::Digit7, false, false, true),
            A::Subspace8 => KeyBind::chord(K::Digit8, false, false, true),
            A::Subspace9 => KeyBind::chord(K::Digit9, false, false, true),

            A::PauseOrCancel => KeyBind::solo(K::Escape),
            A::ToggleCreativeMode => KeyBind::solo(K::Tab),
            A::ToggleCameraView => KeyBind::solo(K::F5),
            A::ToggleFullscreen => KeyBind::solo(K::F11),
            A::ToggleProfiler => KeyBind::solo(K::F3),
            A::QuickSave => KeyBind::chord(K::KeyS, true, false, true),
        }
    }

    pub fn i18n_name_key(&self) -> &'static str {
        use ActionId as A;
        match self {
            A::MoveForward => "ACT_MOVE_FWD",
            A::MoveBackward => "ACT_MOVE_BWD",
            A::MoveLeft => "ACT_MOVE_LEFT",
            A::MoveRight => "ACT_MOVE_RIGHT",
            A::MoveUpJump => "ACT_MOVE_UP",
            A::MoveDownCrouch => "ACT_MOVE_DOWN",
            A::Sprint => "ACT_SPRINT",

            A::ModFineSnap => "ACT_MOD_FINE",
            A::ModLargeStep => "ACT_MOD_LARGE",
            A::ModAltAction => "ACT_MOD_ALT",
            A::ModMultiSelect => "ACT_MOD_MULTI",

            A::ToolWall => "ACT_TOOL_WALL",
            A::ToolBox => "ACT_TOOL_BOX",
            A::ToolRoom => "ACT_TOOL_ROOM",
            A::ToolStrip => "ACT_TOOL_STRIP",
            A::ToolCube => "ACT_TOOL_CUBE",
            A::ToolCut => "ACT_TOOL_CUT",
            A::ToolSlice => "ACT_TOOL_SLICE",
            A::ToolDoorCreator => "ACT_TOOL_DOOR",
            A::ToolPortal => "ACT_TOOL_PORTAL",
            A::ToolPolyhedron => "ACT_TOOL_POLYHEDRON",
            A::ToggleResizeMode => "ACT_TOGGLE_RESIZE",
            A::ToggleFreeRotate => "ACT_TOGGLE_FREE_ROTATE",
            A::EnterCineCam => "ACT_ENTER_CINE",
            A::ToggleSunEditor => "ACT_TOGGLE_SUN",
            A::OpenColorOrPortal => "ACT_OPEN_COLOR",
            A::Eyedropper => "ACT_EYEDROPPER",

            A::Undo => "ACT_UNDO",
            A::Redo => "ACT_REDO",
            A::Copy => "ACT_COPY",
            A::CutToClipboard => "ACT_CUT_CLIP",
            A::Paste => "ACT_PASTE",
            A::DeleteSelection => "ACT_DELETE",
            A::SelectSwitchAxis => "ACT_SEL_AXIS",
            A::SelectRotate => "ACT_SEL_ROTATE",
            A::SelectResetRotation => "ACT_SEL_RESET_ROT",
            A::SelectMirror => "ACT_SEL_MIRROR",
            A::SelectGroup => "ACT_SEL_GROUP",
            A::SelectMerge => "ACT_SEL_MERGE",
            A::ManipUp => "ACT_MANIP_UP",
            A::ManipDown => "ACT_MANIP_DOWN",
            A::ManipLeft => "ACT_MANIP_LEFT",
            A::ManipRight => "ACT_MANIP_RIGHT",
            A::DoorFlipState => "ACT_DOOR_FLIP",
            A::BuildCycleAxis => "ACT_BUILD_AXIS",
            A::StripUndoPoint => "ACT_STRIP_UNDO",
            A::StripExtrudeConfirm => "ACT_STRIP_CONFIRM",
            A::SliceToggleOrient => "ACT_SLICE_ORIENT",
            A::DoorToggleType => "ACT_DOOR_TYPE",
            A::DoorConfirmCreate => "ACT_DOOR_CONFIRM",
            A::PortalCycleAxis => "ACT_PORTAL_AXIS",
            A::ToggleToolAngle => "ACT_TOGGLE_TOOL_ANGLE",
            A::CutToggleShape => "ACT_CUT_TOGGLE_SHAPE",

            A::CpApply => "ACT_CP_APPLY",
            A::CpUvUp => "ACT_CP_UV_UP",
            A::CpUvDown => "ACT_CP_UV_DOWN",
            A::CpUvLeft => "ACT_CP_UV_LEFT",
            A::CpUvRight => "ACT_CP_UV_RIGHT",
            A::CpUvScaleUp => "ACT_CP_SCALE_UP",
            A::CpUvScaleDown => "ACT_CP_SCALE_DOWN",
            A::CpUvScaleLeft => "ACT_CP_SCALE_LEFT",
            A::CpUvScaleRight => "ACT_CP_SCALE_RIGHT",
            A::CpUvRotCw => "ACT_CP_ROT_CW",
            A::CpUvRotCcw => "ACT_CP_ROT_CCW",
            A::CpUvToggleRotateMode => "ACT_CP_ROT_MODE",
            A::CpUvFlipH => "ACT_CP_FLIP_H",
            A::CpUvFlipV => "ACT_CP_FLIP_V",
            A::CpDeleteTex => "ACT_CP_DEL_TEX",

            A::CineAddOrEdit => "ACT_CINE_ADD_EDIT",
            A::CineDelete => "ACT_CINE_DEL",
            A::CineMenu => "ACT_CINE_MENU",
            A::CineToggleLoop => "ACT_CINE_LOOP",
            A::CinePreview => "ACT_CINE_PREVIEW",
            A::CineCycleFps => "ACT_CINE_FPS",
            A::CineTogglePlayers => "ACT_CINE_PLAYERS",
            A::CineRenderVideo => "ACT_CINE_RENDER",
            A::CineSelectAll => "ACT_CINE_SEL_ALL",
            A::CineDurUp => "ACT_CINE_DUR_UP",
            A::CineDurDown => "ACT_CINE_DUR_DOWN",
            A::CineTensionInc => "ACT_CINE_TENS_INC",
            A::CineTensionDec => "ACT_CINE_TENS_DEC",
            A::CineEaseInc => "ACT_CINE_EASE_INC",
            A::CineEaseDec => "ACT_CINE_EASE_DEC",
            A::CineReorderLeft => "ACT_CINE_REORD_L",
            A::CineReorderRight => "ACT_CINE_REORD_R",

            A::SunTimeUp => "ACT_SUN_TIME_UP",
            A::SunTimeDown => "ACT_SUN_TIME_DOWN",
            A::SunRotLeft => "ACT_SUN_ROT_L",
            A::SunRotRight => "ACT_SUN_ROT_R",
            A::SunSpeedUp => "ACT_SUN_SPD_UP",
            A::SunSpeedDown => "ACT_SUN_SPD_DOWN",
            A::SunApply => "ACT_SUN_APPLY",

            A::Subspace0 => "ACT_SUB_0",
            A::Subspace1 => "ACT_SUB_1",
            A::Subspace2 => "ACT_SUB_2",
            A::Subspace3 => "ACT_SUB_3",
            A::Subspace4 => "ACT_SUB_4",
            A::Subspace5 => "ACT_SUB_5",
            A::Subspace6 => "ACT_SUB_6",
            A::Subspace7 => "ACT_SUB_7",
            A::Subspace8 => "ACT_SUB_8",
            A::Subspace9 => "ACT_SUB_9",

            A::PauseOrCancel => "ACT_PAUSE_CANCEL",
            A::ToggleCreativeMode => "ACT_TOGGLE_MODE",
            A::ToggleCameraView => "ACT_TOGGLE_CAM_VIEW",
            A::ToggleFullscreen => "ACT_FULLSCREEN",
            A::ToggleProfiler => "ACT_PROFILER",
            A::QuickSave => "ACT_QUICK_SAVE",
        }
    }

    pub fn context_badge_key(&self) -> &'static str {
        use ActionId as A;
        match self {
            A::MoveForward
            | A::MoveBackward
            | A::MoveLeft
            | A::MoveRight
            | A::MoveUpJump
            | A::MoveDownCrouch => "CTX_BADGE_MOVE",
            A::Sprint => "CTX_BADGE_ADVENTURE",
            A::ModFineSnap => "CTX_BADGE_CREATIVE_ALL",
            A::ModLargeStep => "CTX_BADGE_CREATIVE_ALL",
            A::ModAltAction => "CTX_BADGE_CREATIVE",
            A::ModMultiSelect => "CTX_BADGE_SEL_CINE",
            A::SelectSwitchAxis
            | A::SelectRotate
            | A::SelectResetRotation
            | A::SelectMirror
            | A::SelectGroup
            | A::SelectMerge
            | A::ManipUp
            | A::ManipDown
            | A::ManipLeft
            | A::ManipRight => "CTX_BADGE_SELECT",
            A::DoorFlipState => "CTX_BADGE_SEL_DOOR",
            A::BuildCycleAxis => "CTX_BADGE_BUILD",
            A::StripUndoPoint | A::StripExtrudeConfirm => "CTX_BADGE_STRIP",
            A::SliceToggleOrient => "CTX_BADGE_SLICE",
            A::DoorToggleType | A::DoorConfirmCreate => "CTX_BADGE_DOOR",
            A::PortalCycleAxis => "CTX_BADGE_PORTAL",
            A::ToggleToolAngle => "CTX_BADGE_ANGLE_TOOLS",
            A::CutToggleShape => "CTX_BADGE_CUT",
            A::Undo | A::Redo => "CTX_BADGE_EDIT_ALL",
            A::OpenColorOrPortal => "CTX_BADGE_CR_CINE_CP",
            A::Eyedropper => "CTX_BADGE_CR_CINE",
            A::ToggleSunEditor => "CTX_BADGE_CR_SUN",
            A::CpApply
            | A::CpUvUp
            | A::CpUvDown
            | A::CpUvLeft
            | A::CpUvRight
            | A::CpUvScaleUp
            | A::CpUvScaleDown
            | A::CpUvScaleLeft
            | A::CpUvScaleRight
            | A::CpUvRotCw
            | A::CpUvRotCcw
            | A::CpUvToggleRotateMode
            | A::CpUvFlipH
            | A::CpUvFlipV
            | A::CpDeleteTex => "CTX_BADGE_PALETTE",
            A::CineAddOrEdit
            | A::CineDelete
            | A::CineMenu
            | A::CineToggleLoop
            | A::CinePreview
            | A::CineCycleFps
            | A::CineTogglePlayers
            | A::CineRenderVideo
            | A::CineSelectAll
            | A::CineDurUp
            | A::CineDurDown
            | A::CineTensionInc
            | A::CineTensionDec
            | A::CineEaseInc
            | A::CineEaseDec
            | A::CineReorderLeft
            | A::CineReorderRight => "CTX_BADGE_CINE",
            A::SunTimeUp
            | A::SunTimeDown
            | A::SunRotLeft
            | A::SunRotRight
            | A::SunSpeedUp
            | A::SunSpeedDown
            | A::SunApply => "CTX_BADGE_SUN",
            A::Subspace0
            | A::Subspace1
            | A::Subspace2
            | A::Subspace3
            | A::Subspace4
            | A::Subspace5
            | A::Subspace6
            | A::Subspace7
            | A::Subspace8
            | A::Subspace9 => "CTX_BADGE_SUBSPACES",
            A::PauseOrCancel | A::ToggleFullscreen | A::ToggleProfiler => "CTX_BADGE_GLOBAL",
            A::ToggleCreativeMode | A::ToggleCameraView => "CTX_BADGE_GAME",
            A::QuickSave => "CTX_BADGE_CR_CINE",
            _ => "CTX_BADGE_CREATIVE",
        }
    }
}

fn deserialize_bindings<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<ActionId, Option<KeyBind>>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = BTreeMap::<String, Option<KeyBind>>::deserialize(deserializer)?;
    let mut out = BTreeMap::new();
    for (k, v) in raw {
        if let Ok(act) = serde_json::from_value::<ActionId>(serde_json::Value::String(k)) {
            out.insert(act, v);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlsConfig {
    #[serde(alias = "ui_volume")]
    pub audio_volume: f32, // 0.0..=100.0 (UI & action volume)
    #[serde(alias = "media_volume")]
    pub world_volume: f32, // 0.0..=100.0 (World & media volume)
    #[serde(deserialize_with = "deserialize_bindings")]
    pub bindings: BTreeMap<ActionId, Option<KeyBind>>,
}

impl Default for ControlsConfig {
    fn default() -> Self {
        let mut bindings = BTreeMap::new();
        for &act in ActionId::ALL {
            bindings.insert(act, Some(act.default_bind()));
        }
        Self {
            audio_volume: 100.0,
            world_volume: 100.0,
            bindings,
        }
    }
}

impl ControlsConfig {
    pub fn clamp_and_fill_missing(&mut self) {
        self.audio_volume = self.audio_volume.clamp(0.0, 100.0);
        self.world_volume = self.world_volume.clamp(0.0, 100.0);
        self.bindings.remove(&ActionId::ToggleProfiler);
        for &act in ActionId::ALL {
            if !self.bindings.contains_key(&act) {
                self.bindings.insert(act, Some(act.default_bind()));
            } else if !act.is_optional() {
                if self.bindings.get(&act).copied().flatten().is_none() {
                    self.bindings.insert(act, Some(act.default_bind()));
                }
            }
        }
    }

    pub fn load_from_file(path: &str) -> Self {
        let read_cfg = |p: &str| -> Option<Self> {
            let content = std::fs::read_to_string(p).ok()?;
            let mut cfg = serde_json::from_str::<Self>(&content).ok()?;
            cfg.clamp_and_fill_missing();
            Some(cfg)
        };

        if let Some(cfg) = read_cfg(path) {
            return cfg;
        }
        if let Some(file_name) = std::path::Path::new(path).file_name() {
            if std::path::Path::new(path) != std::path::Path::new(file_name) {
                if let Some(file_str) = file_name.to_str() {
                    if let Some(cfg) = read_cfg(file_str) {
                        return cfg;
                    }
                }
            }
        }
        Self::default()
    }

    pub fn save_to_file(&self, path: &str) -> Result<(), String> {
        if let Some(parent) = std::path::Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let mut clean = self.clone();
        clean.clamp_and_fill_missing();
        let json = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    pub fn reset_bindings_to_default(&mut self) {
        let keep_vol = self.audio_volume;
        let keep_world_vol = self.world_volume;
        *self = Self::default();
        self.audio_volume = keep_vol.clamp(0.0, 100.0);
        self.world_volume = keep_world_vol.clamp(0.0, 100.0);
    }

    #[allow(dead_code)]
    #[inline]
    pub fn ui_volume(&self) -> f32 {
        self.audio_volume
    }

    #[allow(dead_code)]
    #[inline]
    pub fn set_ui_volume(&mut self, val: f32) {
        self.audio_volume = val.clamp(0.0, 100.0);
    }

    #[allow(dead_code)]
    #[inline]
    pub fn set_world_volume(&mut self, val: f32) {
        self.world_volume = val.clamp(0.0, 100.0);
    }

    #[inline]
    pub fn get(&self, action: ActionId) -> Option<KeyBind> {
        match self.bindings.get(&action) {
            Some(opt) => *opt,
            None => Some(action.default_bind()),
        }
    }

    pub fn display_for(&self, action: ActionId, lang: Language) -> String {
        match self.get(action) {
            Some(b) => b.display_string(lang),
            None => tr(lang, "CTRL_UNBOUND").to_string(),
        }
    }

    pub fn short_display_for(&self, action: ActionId, lang: Language) -> String {
        match self.get(action) {
            Some(b) => b.short_display(lang),
            None => "-".to_string(),
        }
    }

    pub fn try_set_binding(
        &mut self,
        target: ActionId,
        mut candidate: KeyBind,
    ) -> Result<(), ActionId> {
        if target.is_solo_only() {
            candidate.ctrl = false;
            candidate.shift = false;
            candidate.alt = false;
        }
        self.bindings.insert(target, Some(candidate));
        Ok(())
    }

    pub fn clear_optional_binding(&mut self, target: ActionId) -> bool {
        if target.is_optional() {
            self.bindings.insert(target, None);
            true
        } else {
            false
        }
    }

    pub fn try_reset_single(&mut self, target: ActionId) -> Result<(), ActionId> {
        self.try_set_binding(target, target.default_bind())
    }

    pub fn try_toggle_lr(&mut self, target: ActionId) -> Result<bool, ActionId> {
        let Some(mut cur) = self.get(target) else {
            return Ok(false);
        };
        if cur.has_mods() || !cur.key.can_toggle_lr() {
            return Ok(false);
        }
        cur.key = cur.key.toggle_lr();
        self.try_set_binding(target, cur)?;
        Ok(true)
    }

    /// Возвращает список всех не-модификаторных действий, которые прямо сейчас
    /// совпадают с нажатой клавишей и одновременно активны в текущем контексте.
    pub fn find_conflicting_active_actions(
        &self,
        key: KeyCode,
        active_contexts: u32,
        keys_pressed: &HashSet<KeyCode>,
        mod_ctrl: bool,
        mod_shift: bool,
        mod_alt: bool,
    ) -> Vec<ActionId> {
        let mut matched = Vec::new();
        for &act in ActionId::ALL {
            if act.is_modifier_action() {
                continue;
            }
            if (act.context_mask() & active_contexts) == 0 {
                continue;
            }
            if self.matches_discrete_press(
                act,
                key,
                active_contexts,
                keys_pressed,
                mod_ctrl,
                mod_shift,
                mod_alt,
            ) {
                matched.push(act);
            }
        }
        matched
    }

    #[inline]
    pub fn current_sys_mods(
        keys_pressed: &HashSet<KeyCode>,
        mod_ctrl: bool,
        mod_shift: bool,
        mod_alt: bool,
    ) -> (bool, bool, bool) {
        let ctrl = mod_ctrl
            || keys_pressed.contains(&KeyCode::ControlLeft)
            || keys_pressed.contains(&KeyCode::ControlRight);
        let shift = mod_shift
            || keys_pressed.contains(&KeyCode::ShiftLeft)
            || keys_pressed.contains(&KeyCode::ShiftRight);
        let alt = mod_alt
            || keys_pressed.contains(&KeyCode::AltLeft)
            || keys_pressed.contains(&KeyCode::AltRight);
        (ctrl, shift, alt)
    }

    #[inline]
    pub fn is_modifier_held(&self, action: ActionId, keys_pressed: &HashSet<KeyCode>) -> bool {
        let Some(bind) = self.get(action) else {
            return false;
        };
        bind.key.is_pressed(keys_pressed)
    }

    /// Проверяет одиночное нажатие клавиши для действия в рамках активной маски контекстов.
    /// Учитывает приоритет более специфичных комбинаций с модификаторами (напр., `Ctrl+C` блокирует `C`, `Alt+1` блокирует `1`),
    /// а также не мешает базовым действиям, если зажат только модификатор движения вниз или крупного шага.
    pub fn matches_discrete_press(
        &self,
        action: ActionId,
        key: KeyCode,
        active_contexts: u32,
        keys_pressed: &HashSet<KeyCode>,
        mod_ctrl: bool,
        mod_shift: bool,
        mod_alt: bool,
    ) -> bool {
        let Some(bind) = self.get(action) else {
            return false;
        };
        if !bind.key.matches_key(key) {
            return false;
        }
        let (cur_ctrl, cur_shift, cur_alt) =
            Self::current_sys_mods(keys_pressed, mod_ctrl, mod_shift, mod_alt);

        if bind.matches_chord(key, cur_ctrl, cur_shift, cur_alt) {
            return true;
        }

        // Fallback: дополнительно зажатый Shift (спуск вниз / крупный шаг / выравнивание 90°)
        // не блокирует бинды без Shift, если в активном контексте нет более специфичной комбинации.
        if !bind.shift && cur_shift && bind.ctrl == cur_ctrl && bind.alt == cur_alt {
            let has_more_specific = ActionId::ALL.iter().any(|&other| {
                if other == action || (other.context_mask() & active_contexts) == 0 {
                    return false;
                }
                if let Some(ob) = self.get(other) {
                    ob.mod_count() > bind.mod_count()
                        && ob.matches_chord(key, cur_ctrl, cur_shift, cur_alt)
                } else {
                    false
                }
            });
            if !has_more_specific {
                return true;
            }
        }
        false
    }

    /// Проверяет, соответствует ли нажатая клавиша действию с точными модификаторами (или с любым из
    /// модификаторов редактирования, если `allow_edit_mods` == true и нет более специфичного бинда).
    pub fn matches_directed_press(
        &self,
        action: ActionId,
        key: KeyCode,
        active_contexts: u32,
        keys_pressed: &HashSet<KeyCode>,
        mod_ctrl: bool,
        mod_shift: bool,
        mod_alt: bool,
    ) -> bool {
        let Some(bind) = self.get(action) else {
            return false;
        };
        if !bind.key.matches_key(key) {
            return false;
        }
        let (cur_ctrl, cur_shift, cur_alt) =
            Self::current_sys_mods(keys_pressed, mod_ctrl, mod_shift, mod_alt);
        if bind.matches_chord(key, cur_ctrl, cur_shift, cur_alt) {
            return true;
        }
        if !bind.has_mods() {
            let has_more_specific = ActionId::ALL.iter().any(|&other| {
                if other == action || (other.context_mask() & active_contexts) == 0 {
                    return false;
                }
                if let Some(ob) = self.get(other) {
                    ob.has_mods() && ob.matches_chord(key, cur_ctrl, cur_shift, cur_alt)
                } else {
                    false
                }
            });
            return !has_more_specific;
        }
        false
    }

    /// Проверяет удержание непрерывного действия (стрелки манипуляции, UV, Солнце, Кинокамера).
    pub fn is_continuous_held(
        &self,
        action: ActionId,
        active_contexts: u32,
        keys_pressed: &HashSet<KeyCode>,
        mod_ctrl: bool,
        mod_shift: bool,
        mod_alt: bool,
    ) -> bool {
        let Some(bind) = self.get(action) else {
            return false;
        };
        let (cur_ctrl, cur_shift, cur_alt) =
            Self::current_sys_mods(keys_pressed, mod_ctrl, mod_shift, mod_alt);
        if !bind.is_held(keys_pressed, cur_ctrl, cur_shift, cur_alt) {
            return false;
        }
        if !bind.has_mods() {
            let has_more_specific = ActionId::ALL.iter().any(|&other| {
                if other == action || (other.context_mask() & active_contexts) == 0 {
                    return false;
                }
                if let Some(ob) = self.get(other) {
                    ob.has_mods()
                        && ob.key.overlaps_with(&bind.key)
                        && ob.is_held(keys_pressed, cur_ctrl, cur_shift, cur_alt)
                } else {
                    false
                }
            });
            if has_more_specific {
                return false;
            }
        }
        true
    }

    /// Проверка удержания клавиш 3D-движения (WASD / Space / LShift).
    /// Подавляет движение, если прямо сейчас зажата сторонняя комбинация с модификатором (напр. `Ctrl+A` или `Ctrl+Alt+S`).
    pub fn is_movement_held(
        &self,
        action: ActionId,
        active_contexts: u32,
        keys_pressed: &HashSet<KeyCode>,
        mod_ctrl: bool,
        mod_shift: bool,
        mod_alt: bool,
    ) -> bool {
        let Some(bind) = self.get(action) else {
            return false;
        };
        if !bind.key.is_pressed(keys_pressed) {
            return false;
        }
        let (cur_ctrl, cur_shift, cur_alt) =
            Self::current_sys_mods(keys_pressed, mod_ctrl, mod_shift, mod_alt);

        let blocked_by_chord = ActionId::ALL.iter().any(|&other| {
            if other == action
                || other.is_modifier_action()
                || (other.context_mask() & active_contexts) == 0
            {
                return false;
            }
            if let Some(ob) = self.get(other) {
                ob.has_mods()
                    && ob.key.overlaps_with(&bind.key)
                    && ob.is_held(keys_pressed, cur_ctrl, cur_shift, cur_alt)
            } else {
                false
            }
        });
        !blocked_by_chord
    }
}

#[inline]
pub fn is_modifier_keycode(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::ControlLeft
            | KeyCode::ControlRight
            | KeyCode::ShiftLeft
            | KeyCode::ShiftRight
            | KeyCode::AltLeft
            | KeyCode::AltRight
            | KeyCode::SuperLeft
            | KeyCode::SuperRight
    )
}

pub fn keycode_to_str(key: KeyCode) -> &'static str {
    use KeyCode as K;
    match key {
        K::KeyA => "KeyA",
        K::KeyB => "KeyB",
        K::KeyC => "KeyC",
        K::KeyD => "KeyD",
        K::KeyE => "KeyE",
        K::KeyF => "KeyF",
        K::KeyG => "KeyG",
        K::KeyH => "KeyH",
        K::KeyI => "KeyI",
        K::KeyJ => "KeyJ",
        K::KeyK => "KeyK",
        K::KeyL => "KeyL",
        K::KeyM => "KeyM",
        K::KeyN => "KeyN",
        K::KeyO => "KeyO",
        K::KeyP => "KeyP",
        K::KeyQ => "KeyQ",
        K::KeyR => "KeyR",
        K::KeyS => "KeyS",
        K::KeyT => "KeyT",
        K::KeyU => "KeyU",
        K::KeyV => "KeyV",
        K::KeyW => "KeyW",
        K::KeyX => "KeyX",
        K::KeyY => "KeyY",
        K::KeyZ => "KeyZ",
        K::Digit0 => "Digit0",
        K::Digit1 => "Digit1",
        K::Digit2 => "Digit2",
        K::Digit3 => "Digit3",
        K::Digit4 => "Digit4",
        K::Digit5 => "Digit5",
        K::Digit6 => "Digit6",
        K::Digit7 => "Digit7",
        K::Digit8 => "Digit8",
        K::Digit9 => "Digit9",
        K::F1 => "F1",
        K::F2 => "F2",
        K::F3 => "F3",
        K::F4 => "F4",
        K::F5 => "F5",
        K::F6 => "F6",
        K::F7 => "F7",
        K::F8 => "F8",
        K::F9 => "F9",
        K::F10 => "F10",
        K::F11 => "F11",
        K::F12 => "F12",
        K::F13 => "F13",
        K::F14 => "F14",
        K::F15 => "F15",
        K::F16 => "F16",
        K::F17 => "F17",
        K::F18 => "F18",
        K::F19 => "F19",
        K::F20 => "F20",
        K::F21 => "F21",
        K::F22 => "F22",
        K::F23 => "F23",
        K::F24 => "F24",
        K::Space => "Space",
        K::Enter => "Enter",
        K::Escape => "Escape",
        K::Backspace => "Backspace",
        K::Tab => "Tab",
        K::Delete => "Delete",
        K::Insert => "Insert",
        K::Home => "Home",
        K::End => "End",
        K::PageUp => "PageUp",
        K::PageDown => "PageDown",
        K::ArrowUp => "ArrowUp",
        K::ArrowDown => "ArrowDown",
        K::ArrowLeft => "ArrowLeft",
        K::ArrowRight => "ArrowRight",
        K::ShiftLeft => "ShiftLeft",
        K::ShiftRight => "ShiftRight",
        K::ControlLeft => "ControlLeft",
        K::ControlRight => "ControlRight",
        K::AltLeft => "AltLeft",
        K::AltRight => "AltRight",
        K::SuperLeft => "SuperLeft",
        K::SuperRight => "SuperRight",
        K::CapsLock => "CapsLock",
        K::NumLock => "NumLock",
        K::ScrollLock => "ScrollLock",
        K::Pause => "Pause",
        K::PrintScreen => "PrintScreen",
        K::ContextMenu => "ContextMenu",
        K::Backquote => "Backquote",
        K::Minus => "Minus",
        K::Equal => "Equal",
        K::BracketLeft => "BracketLeft",
        K::BracketRight => "BracketRight",
        K::Backslash => "Backslash",
        K::Semicolon => "Semicolon",
        K::Quote => "Quote",
        K::Comma => "Comma",
        K::Period => "Period",
        K::Slash => "Slash",
        K::Numpad0 => "Numpad0",
        K::Numpad1 => "Numpad1",
        K::Numpad2 => "Numpad2",
        K::Numpad3 => "Numpad3",
        K::Numpad4 => "Numpad4",
        K::Numpad5 => "Numpad5",
        K::Numpad6 => "Numpad6",
        K::Numpad7 => "Numpad7",
        K::Numpad8 => "Numpad8",
        K::Numpad9 => "Numpad9",
        K::NumpadAdd => "NumpadAdd",
        K::NumpadSubtract => "NumpadSubtract",
        K::NumpadMultiply => "NumpadMultiply",
        K::NumpadDivide => "NumpadDivide",
        K::NumpadDecimal => "NumpadDecimal",
        K::NumpadEnter => "NumpadEnter",
        K::NumpadEqual => "NumpadEqual",
        _ => "Unknown",
    }
}

pub fn str_to_keycode(s: &str) -> Option<KeyCode> {
    use KeyCode as K;
    match s {
        "KeyA" => Some(K::KeyA),
        "KeyB" => Some(K::KeyB),
        "KeyC" => Some(K::KeyC),
        "KeyD" => Some(K::KeyD),
        "KeyE" => Some(K::KeyE),
        "KeyF" => Some(K::KeyF),
        "KeyG" => Some(K::KeyG),
        "KeyH" => Some(K::KeyH),
        "KeyI" => Some(K::KeyI),
        "KeyJ" => Some(K::KeyJ),
        "KeyK" => Some(K::KeyK),
        "KeyL" => Some(K::KeyL),
        "KeyM" => Some(K::KeyM),
        "KeyN" => Some(K::KeyN),
        "KeyO" => Some(K::KeyO),
        "KeyP" => Some(K::KeyP),
        "KeyQ" => Some(K::KeyQ),
        "KeyR" => Some(K::KeyR),
        "KeyS" => Some(K::KeyS),
        "KeyT" => Some(K::KeyT),
        "KeyU" => Some(K::KeyU),
        "KeyV" => Some(K::KeyV),
        "KeyW" => Some(K::KeyW),
        "KeyX" => Some(K::KeyX),
        "KeyY" => Some(K::KeyY),
        "KeyZ" => Some(K::KeyZ),
        "Digit0" => Some(K::Digit0),
        "Digit1" => Some(K::Digit1),
        "Digit2" => Some(K::Digit2),
        "Digit3" => Some(K::Digit3),
        "Digit4" => Some(K::Digit4),
        "Digit5" => Some(K::Digit5),
        "Digit6" => Some(K::Digit6),
        "Digit7" => Some(K::Digit7),
        "Digit8" => Some(K::Digit8),
        "Digit9" => Some(K::Digit9),
        "F1" => Some(K::F1),
        "F2" => Some(K::F2),
        "F3" => Some(K::F3),
        "F4" => Some(K::F4),
        "F5" => Some(K::F5),
        "F6" => Some(K::F6),
        "F7" => Some(K::F7),
        "F8" => Some(K::F8),
        "F9" => Some(K::F9),
        "F10" => Some(K::F10),
        "F11" => Some(K::F11),
        "F12" => Some(K::F12),
        "F13" => Some(K::F13),
        "F14" => Some(K::F14),
        "F15" => Some(K::F15),
        "F16" => Some(K::F16),
        "F17" => Some(K::F17),
        "F18" => Some(K::F18),
        "F19" => Some(K::F19),
        "F20" => Some(K::F20),
        "F21" => Some(K::F21),
        "F22" => Some(K::F22),
        "F23" => Some(K::F23),
        "F24" => Some(K::F24),
        "Space" => Some(K::Space),
        "Enter" => Some(K::Enter),
        "Escape" => Some(K::Escape),
        "Backspace" => Some(K::Backspace),
        "Tab" => Some(K::Tab),
        "Delete" => Some(K::Delete),
        "Insert" => Some(K::Insert),
        "Home" => Some(K::Home),
        "End" => Some(K::End),
        "PageUp" => Some(K::PageUp),
        "PageDown" => Some(K::PageDown),
        "ArrowUp" => Some(K::ArrowUp),
        "ArrowDown" => Some(K::ArrowDown),
        "ArrowLeft" => Some(K::ArrowLeft),
        "ArrowRight" => Some(K::ArrowRight),
        "ShiftLeft" => Some(K::ShiftLeft),
        "ShiftRight" => Some(K::ShiftRight),
        "ControlLeft" => Some(K::ControlLeft),
        "ControlRight" => Some(K::ControlRight),
        "AltLeft" => Some(K::AltLeft),
        "AltRight" => Some(K::AltRight),
        "SuperLeft" => Some(K::SuperLeft),
        "SuperRight" => Some(K::SuperRight),
        "CapsLock" => Some(K::CapsLock),
        "NumLock" => Some(K::NumLock),
        "ScrollLock" => Some(K::ScrollLock),
        "Pause" => Some(K::Pause),
        "PrintScreen" => Some(K::PrintScreen),
        "ContextMenu" => Some(K::ContextMenu),
        "Backquote" => Some(K::Backquote),
        "Minus" => Some(K::Minus),
        "Equal" => Some(K::Equal),
        "BracketLeft" => Some(K::BracketLeft),
        "BracketRight" => Some(K::BracketRight),
        "Backslash" => Some(K::Backslash),
        "Semicolon" => Some(K::Semicolon),
        "Quote" => Some(K::Quote),
        "Comma" => Some(K::Comma),
        "Period" => Some(K::Period),
        "Slash" => Some(K::Slash),
        "Numpad0" => Some(K::Numpad0),
        "Numpad1" => Some(K::Numpad1),
        "Numpad2" => Some(K::Numpad2),
        "Numpad3" => Some(K::Numpad3),
        "Numpad4" => Some(K::Numpad4),
        "Numpad5" => Some(K::Numpad5),
        "Numpad6" => Some(K::Numpad6),
        "Numpad7" => Some(K::Numpad7),
        "Numpad8" => Some(K::Numpad8),
        "Numpad9" => Some(K::Numpad9),
        "NumpadAdd" => Some(K::NumpadAdd),
        "NumpadSubtract" => Some(K::NumpadSubtract),
        "NumpadMultiply" => Some(K::NumpadMultiply),
        "NumpadDivide" => Some(K::NumpadDivide),
        "NumpadDecimal" => Some(K::NumpadDecimal),
        "NumpadEnter" => Some(K::NumpadEnter),
        "NumpadEqual" => Some(K::NumpadEqual),
        _ => None,
    }
}

pub fn keycode_display_name(key: KeyCode, lang: Language) -> &'static str {
    use KeyCode as K;
    match key {
        K::KeyA => "A",
        K::KeyB => "B",
        K::KeyC => "C",
        K::KeyD => "D",
        K::KeyE => "E",
        K::KeyF => "F",
        K::KeyG => "G",
        K::KeyH => "H",
        K::KeyI => "I",
        K::KeyJ => "J",
        K::KeyK => "K",
        K::KeyL => "L",
        K::KeyM => "M",
        K::KeyN => "N",
        K::KeyO => "O",
        K::KeyP => "P",
        K::KeyQ => "Q",
        K::KeyR => "R",
        K::KeyS => "S",
        K::KeyT => "T",
        K::KeyU => "U",
        K::KeyV => "V",
        K::KeyW => "W",
        K::KeyX => "X",
        K::KeyY => "Y",
        K::KeyZ => "Z",
        K::Digit0 => "0",
        K::Digit1 => "1",
        K::Digit2 => "2",
        K::Digit3 => "3",
        K::Digit4 => "4",
        K::Digit5 => "5",
        K::Digit6 => "6",
        K::Digit7 => "7",
        K::Digit8 => "8",
        K::Digit9 => "9",
        K::F1 => "F1",
        K::F2 => "F2",
        K::F3 => "F3",
        K::F4 => "F4",
        K::F5 => "F5",
        K::F6 => "F6",
        K::F7 => "F7",
        K::F8 => "F8",
        K::F9 => "F9",
        K::F10 => "F10",
        K::F11 => "F11",
        K::F12 => "F12",
        K::F13 => "F13",
        K::F14 => "F14",
        K::F15 => "F15",
        K::F16 => "F16",
        K::F17 => "F17",
        K::F18 => "F18",
        K::F19 => "F19",
        K::F20 => "F20",
        K::F21 => "F21",
        K::F22 => "F22",
        K::F23 => "F23",
        K::F24 => "F24",
        K::Space => crate::i18n::tr(lang, "KEY_SPACE"),
        K::Enter => "Enter",
        K::Escape => "Esc",
        K::Backspace => "Backspace",
        K::Tab => "Tab",
        K::Delete => "Del",
        K::Insert => "Ins",
        K::Home => "Home",
        K::End => "End",
        K::PageUp => "PgUp",
        K::PageDown => "PgDn",
        K::ArrowUp => crate::i18n::tr(lang, "KEY_UP"),
        K::ArrowDown => crate::i18n::tr(lang, "KEY_DOWN"),
        K::ArrowLeft => crate::i18n::tr(lang, "KEY_LEFT"),
        K::ArrowRight => crate::i18n::tr(lang, "KEY_RIGHT"),
        K::ShiftLeft => "LShift",
        K::ShiftRight => "RShift",
        K::ControlLeft => "LCtrl",
        K::ControlRight => "RCtrl",
        K::AltLeft => "LAlt",
        K::AltRight => "RAlt",
        K::SuperLeft => "LWin",
        K::SuperRight => "RWin",
        K::CapsLock => "Caps",
        K::NumLock => "NumLock",
        K::ScrollLock => "ScrLk",
        K::Pause => "Pause",
        K::PrintScreen => "PrtSc",
        K::ContextMenu => "Menu",
        K::Backquote => "`",
        K::Minus => "-",
        K::Equal => "=",
        K::BracketLeft => "[",
        K::BracketRight => "]",
        K::Backslash => "\\",
        K::Semicolon => ";",
        K::Quote => "'",
        K::Comma => ",",
        K::Period => ".",
        K::Slash => "/",
        K::Numpad0 => "Num0",
        K::Numpad1 => "Num1",
        K::Numpad2 => "Num2",
        K::Numpad3 => "Num3",
        K::Numpad4 => "Num4",
        K::Numpad5 => "Num5",
        K::Numpad6 => "Num6",
        K::Numpad7 => "Num7",
        K::Numpad8 => "Num8",
        K::Numpad9 => "Num9",
        K::NumpadAdd => "Num+",
        K::NumpadSubtract => "Num-",
        K::NumpadMultiply => "Num*",
        K::NumpadDivide => "Num/",
        K::NumpadDecimal => "Num.",
        K::NumpadEnter => "NumEnter",
        K::NumpadEqual => "Num=",
        _ => "Key",
    }
}