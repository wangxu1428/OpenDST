use serde::{Deserialize, Serialize};

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum NativeComponentKind {
    Transform,
    AnimState,
    Network,
    SoundEmitter,
    MiniMapEntity,
    Follower,
    DynamicShadow,
    Light,
    Physics,
    VFXEffect,
    DebugRender,
    ClientSleepable,
    LightWatcher,
    Label,
    GroundCreepEntity,
    WaveComponent,
    Tag,
    ImageWidget,
    UITransform,
    TextEditWidget,
    PhysicsWaker,
    Image,
    ShadowManager,
    RoadManager,
    EnvelopeManager,
    PostProcessor,
    FontManager,
    MapLayerManager,
    MiniMap,
    ShardNetwork,
    MapExplorer,
    ShardClient,
    ServerNonSleepable,
    TextWidget,
    GraphicsOptions,
    Map,
    Pathfinder,
    GroundCreep,
    NetworkProxy,
    TwitchOptions,
    AccountManager,
    WorldMap,
    NineSlice,
    VideoWidget,
}

impl NativeComponentKind {
    pub const COUNT: usize = 44;

    pub const ALL: [NativeComponentKind; Self::COUNT] = [
        Self::Transform,
        Self::AnimState,
        Self::Network,
        Self::SoundEmitter,
        Self::MiniMapEntity,
        Self::Follower,
        Self::DynamicShadow,
        Self::Light,
        Self::Physics,
        Self::VFXEffect,
        Self::DebugRender,
        Self::ClientSleepable,
        Self::LightWatcher,
        Self::Label,
        Self::GroundCreepEntity,
        Self::WaveComponent,
        Self::Tag,
        Self::ImageWidget,
        Self::UITransform,
        Self::TextEditWidget,
        Self::PhysicsWaker,
        Self::Image,
        Self::ShadowManager,
        Self::RoadManager,
        Self::EnvelopeManager,
        Self::PostProcessor,
        Self::FontManager,
        Self::MapLayerManager,
        Self::MiniMap,
        Self::ShardNetwork,
        Self::MapExplorer,
        Self::ShardClient,
        Self::ServerNonSleepable,
        Self::TextWidget,
        Self::GraphicsOptions,
        Self::Map,
        Self::Pathfinder,
        Self::GroundCreep,
        Self::NetworkProxy,
        Self::TwitchOptions,
        Self::AccountManager,
        Self::WorldMap,
        Self::NineSlice,
        Self::VideoWidget,
    ];

    pub fn from_klei_name(name: &str) -> Option<Self> {
        match name {
            "Transform" => Some(Self::Transform),
            "AnimState" => Some(Self::AnimState),
            "Network" => Some(Self::Network),
            "SoundEmitter" => Some(Self::SoundEmitter),
            "MiniMapEntity" => Some(Self::MiniMapEntity),
            "Follower" => Some(Self::Follower),
            "DynamicShadow" => Some(Self::DynamicShadow),
            "Light" => Some(Self::Light),
            "Physics" => Some(Self::Physics),
            "VFXEffect" => Some(Self::VFXEffect),
            "DebugRender" => Some(Self::DebugRender),
            "ClientSleepable" => Some(Self::ClientSleepable),
            "LightWatcher" => Some(Self::LightWatcher),
            "Label" => Some(Self::Label),
            "GroundCreepEntity" => Some(Self::GroundCreepEntity),
            "WaveComponent" => Some(Self::WaveComponent),
            "Tag" => Some(Self::Tag),
            "ImageWidget" => Some(Self::ImageWidget),
            "UITransform" => Some(Self::UITransform),
            "TextEditWidget" => Some(Self::TextEditWidget),
            "PhysicsWaker" => Some(Self::PhysicsWaker),
            "Image" => Some(Self::Image),
            "ShadowManager" => Some(Self::ShadowManager),
            "RoadManager" => Some(Self::RoadManager),
            "EnvelopeManager" => Some(Self::EnvelopeManager),
            "PostProcessor" => Some(Self::PostProcessor),
            "FontManager" => Some(Self::FontManager),
            "MapLayerManager" => Some(Self::MapLayerManager),
            "MiniMap" => Some(Self::MiniMap),
            "ShardNetwork" => Some(Self::ShardNetwork),
            "MapExplorer" => Some(Self::MapExplorer),
            "ShardClient" => Some(Self::ShardClient),
            "ServerNonSleepable" => Some(Self::ServerNonSleepable),
            "TextWidget" => Some(Self::TextWidget),
            "GraphicsOptions" => Some(Self::GraphicsOptions),
            "Map" => Some(Self::Map),
            "Pathfinder" => Some(Self::Pathfinder),
            "GroundCreep" => Some(Self::GroundCreep),
            "NetworkProxy" => Some(Self::NetworkProxy),
            "TwitchOptions" => Some(Self::TwitchOptions),
            "AccountManager" => Some(Self::AccountManager),
            "WorldMap" => Some(Self::WorldMap),
            "NineSlice" => Some(Self::NineSlice),
            "VideoWidget" => Some(Self::VideoWidget),
            _ => None,
        }
    }

    pub fn klei_name(self) -> &'static str {
        match self {
            Self::Transform => "Transform",
            Self::AnimState => "AnimState",
            Self::Network => "Network",
            Self::SoundEmitter => "SoundEmitter",
            Self::MiniMapEntity => "MiniMapEntity",
            Self::Follower => "Follower",
            Self::DynamicShadow => "DynamicShadow",
            Self::Light => "Light",
            Self::Physics => "Physics",
            Self::VFXEffect => "VFXEffect",
            Self::DebugRender => "DebugRender",
            Self::ClientSleepable => "ClientSleepable",
            Self::LightWatcher => "LightWatcher",
            Self::Label => "Label",
            Self::GroundCreepEntity => "GroundCreepEntity",
            Self::WaveComponent => "WaveComponent",
            Self::Tag => "Tag",
            Self::ImageWidget => "ImageWidget",
            Self::UITransform => "UITransform",
            Self::TextEditWidget => "TextEditWidget",
            Self::PhysicsWaker => "PhysicsWaker",
            Self::Image => "Image",
            Self::ShadowManager => "ShadowManager",
            Self::RoadManager => "RoadManager",
            Self::EnvelopeManager => "EnvelopeManager",
            Self::PostProcessor => "PostProcessor",
            Self::FontManager => "FontManager",
            Self::MapLayerManager => "MapLayerManager",
            Self::MiniMap => "MiniMap",
            Self::ShardNetwork => "ShardNetwork",
            Self::MapExplorer => "MapExplorer",
            Self::ShardClient => "ShardClient",
            Self::ServerNonSleepable => "ServerNonSleepable",
            Self::TextWidget => "TextWidget",
            Self::GraphicsOptions => "GraphicsOptions",
            Self::Map => "Map",
            Self::Pathfinder => "Pathfinder",
            Self::GroundCreep => "GroundCreep",
            Self::NetworkProxy => "NetworkProxy",
            Self::TwitchOptions => "TwitchOptions",
            Self::AccountManager => "AccountManager",
            Self::WorldMap => "WorldMap",
            Self::NineSlice => "NineSlice",
            Self::VideoWidget => "VideoWidget",
        }
    }

    pub const fn bit(self) -> u64 {
        1u64 << self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub struct NativeComponentMask(pub u64);

impl NativeComponentMask {
    pub const EMPTY: Self = Self(0);

    pub const fn new() -> Self {
        Self::EMPTY
    }

    pub const fn from_kind(kind: NativeComponentKind) -> Self {
        Self(kind.bit())
    }

    pub const fn contains(&self, kind: NativeComponentKind) -> bool {
        self.0 & kind.bit() != 0
    }

    pub fn insert(&mut self, kind: NativeComponentKind) {
        self.0 |= kind.bit();
    }

    pub fn remove(&mut self, kind: NativeComponentKind) {
        self.0 &= !kind.bit();
    }

    pub const fn raw(self) -> u64 {
        self.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn count(self) -> u32 {
        self.0.count_ones()
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

#[cfg(test)]
mod tests {
    use super::{NativeComponentKind as Kind, NativeComponentMask};

    #[test]
    fn all_component_names_roundtrip_and_bits_are_unique() {
        assert_eq!(Kind::ALL.len(), Kind::COUNT);
        let mut seen_bits = 0u64;
        for kind in Kind::ALL {
            assert_eq!(Kind::from_klei_name(kind.klei_name()), Some(kind));
            assert_ne!(kind.bit(), 0);
            assert_eq!(seen_bits & kind.bit(), 0, "duplicate bit for {}", kind.klei_name());
            seen_bits |= kind.bit();
        }
        assert_eq!(Kind::from_klei_name("transform"), None);
        assert_eq!(Kind::from_klei_name("UnknownComponent"), None);
    }

    #[test]
    fn mask_insert_contains_remove_and_count() {
        let mut mask = NativeComponentMask::new();
        assert!(mask.is_empty());
        mask.insert(Kind::Transform);
        mask.insert(Kind::Physics);
        assert!(mask.contains(Kind::Transform));
        assert_eq!(mask.count(), 2);
        assert!(mask.intersects(NativeComponentMask::from_kind(Kind::Physics)));
        assert_eq!(mask.union(NativeComponentMask::from_kind(Kind::Map)).count(), 3);
        mask.remove(Kind::Transform);
        assert!(!mask.contains(Kind::Transform));
        assert_eq!(mask.raw(), Kind::Physics.bit());
    }
}
