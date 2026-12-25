//! OpenDST 无头模拟核：空间索引、SoA 世界与 Lua 5.1 宿主。

#[derive(Debug, thiserror::Error)]
pub enum SimError {
    #[error("资源读取失败: {0}")]
    Provider(String),
    #[error("Lua 执行失败: {0}")]
    Lua(#[from] mlua::Error),
}

/// 读取 Lua 脚本与只读资产存在的接口，支持直接挂载 `opendst_vfs::VirtualFs`。
pub trait ScriptProvider: Send + Sync {
    fn read_script(&self, path: &str) -> Result<String, SimError>;
    fn file_exists(&self, path: &str) -> bool {
        self.read_script(path).is_ok()
    }
}

impl ScriptProvider for opendst_vfs::VirtualFs {
    fn read_script(&self, path: &str) -> Result<String, SimError> {
        self.read_script(path).map_err(|e| SimError::Provider(e.to_string()))
    }
    fn file_exists(&self, path: &str) -> bool {
        self.exists(path)
    }
}

/// 只读从正版 scripts.zip（及同级 data/ 目录）读取脚本与资产，不拷贝游戏内容到仓库。
pub struct ZipScriptProvider {
    path: std::path::PathBuf,
}

impl ZipScriptProvider {
    pub fn new(path: impl Into<std::path::PathBuf>) -> Self { Self { path: path.into() } }
}

impl ScriptProvider for ZipScriptProvider {
    fn read_script(&self, path: &str) -> Result<String, SimError> {
        let file = std::fs::File::open(&self.path).map_err(|e| SimError::Provider(e.to_string()))?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| SimError::Provider(e.to_string()))?;
        let normalized = path.trim_start_matches('/');
        let mut entry = archive.by_name(normalized).map_err(|e| SimError::Provider(e.to_string()))?;
        let mut source = String::new();
        use std::io::Read;
        entry.read_to_string(&mut source).map_err(|e| SimError::Provider(e.to_string()))?;
        Ok(source)
    }
    fn file_exists(&self, path: &str) -> bool {
        let norm = path.replace('\\', "/");
        let norm = norm.trim_start_matches('/');
        if let Some(data_dir) = self.path.parent().and_then(|p| p.parent()) {
            if data_dir.join(norm).is_file() {
                return true;
            }
        }
        self.read_script(norm).is_ok()
    }
}

pub mod spatial;
pub mod tuning;
pub mod ecs;
pub mod systems;
pub mod gameplay;
pub mod worldgen;
pub mod seasons;
pub mod cooking;
pub mod boss_ai;

pub mod world {
    use super::spatial::SpatialGrid2D;
    use std::collections::HashMap;
    /// Wave 1 的存档适配边界；汇总阶段可在本 crate 内为正式 `WorldMapData` 实现它。
    pub trait WorldMapSource {
        fn entity_records(&self) -> Vec<(String, f32, f32)>;
    }
    impl WorldMapSource for opendst_formats::save::WorldMapData {
        fn entity_records(&self) -> Vec<(String, f32, f32)> {
            self.entities.iter().map(|e| (e.prefab.clone(), e.x, e.z)).collect()
        }
    }
    #[derive(Default)] struct TagRegistry { bits: HashMap<String,u64>, next:u32 }
    impl TagRegistry { fn intern(&mut self,s:&str)->u64 { if let Some(b)=self.bits.get(s) { return *b; } if self.next>=64 { return 0; } let b=1u64<<self.next; self.next+=1; self.bits.insert(s.to_owned(),b); b } }
    pub struct SimWorld { pub ids:Vec<u32>, pub pos_x:Vec<f32>, pub pos_y:Vec<f32>, pub pos_z:Vec<f32>, pub vel_x:Vec<f32>, pub vel_z:Vec<f32>, pub tag_masks:Vec<u64>, pub prefab_ids:Vec<String>, pub alive:Vec<bool>, tags:TagRegistry, grid:SpatialGrid2D, index:HashMap<u32,usize>, next_id:u32, tick:u64 }
    impl Default for SimWorld { fn default()->Self { Self::new() } }
    impl SimWorld {
        pub fn new()->Self { Self { ids:vec![],pos_x:vec![],pos_y:vec![],pos_z:vec![],vel_x:vec![],vel_z:vec![],tag_masks:vec![],prefab_ids:vec![],alive:vec![],tags:TagRegistry::default(),grid:SpatialGrid2D::new(4.0),index:HashMap::new(),next_id:1,tick:0 } }
        pub fn intern_tag(&mut self,tag:&str)->u64 { self.tags.intern(tag) }
        pub fn spawn(&mut self,prefab:&str,x:f32,z:f32,tags:&[&str])->u32 { let id=self.next_id; self.next_id=self.next_id.wrapping_add(1).max(1); let mut mask=0; for t in tags { mask|=self.intern_tag(t); } let i=self.ids.len(); self.ids.push(id);self.pos_x.push(x);self.pos_y.push(0.0);self.pos_z.push(z);self.vel_x.push(0.0);self.vel_z.push(0.0);self.tag_masks.push(mask);self.prefab_ids.push(prefab.to_owned());self.alive.push(true);self.index.insert(id,i);self.grid.insert(id,x,z,mask);id }
        pub fn despawn(&mut self,id:u32)->bool { if let Some(&i)=self.index.get(&id) { if self.alive[i] { self.alive[i]=false; self.grid.remove(id,self.pos_x[i],self.pos_z[i]); return true; } } false }
        pub fn entity_count(&self)->usize { self.alive.iter().filter(|v|**v).count() }
        pub fn step(&mut self,dt:f32) { self.tick=self.tick.wrapping_add(1); for i in 0..self.ids.len() { if self.alive[i] { let (ox,oz)=(self.pos_x[i],self.pos_z[i]); self.pos_x[i]+=self.vel_x[i]*dt; self.pos_z[i]+=self.vel_z[i]*dt; self.grid.update(self.ids[i],ox,oz,self.pos_x[i],self.pos_z[i],self.tag_masks[i]); } } }
        pub fn find_entities(&self,cx:f32,cz:f32,radius:f32,must:&[&str],cant:&[&str])->Vec<u32> { let mut m=0;let mut c=0; for t in must { if let Some(b)=self.tags.bits.get(*t) { m|=*b; } else { return vec![]; } } for t in cant { if let Some(b)=self.tags.bits.get(*t) { c|=*b; } } let mut out=Vec::new();self.grid.query_radius_into(cx,cz,radius,m,c,&mut out);out }
        pub fn find_entities_any(&self,cx:f32,cz:f32,radius:f32,must:&[&str],cant:&[&str],any:&[&str])->Vec<u32> {
            let mut ids=self.find_entities(cx,cz,radius,must,cant); if any.is_empty(){return ids;}
            let mut mask=0u64; for tag in any { if let Some(bit)=self.tags.bits.get(*tag){mask|=*bit;} }
            ids.retain(|id|self.index.get(id).map(|i|self.alive[*i] && self.tag_masks[*i]&mask!=0).unwrap_or(false)); ids
        }
        pub fn spawn_batch_records<I,S>(&mut self,iter:I) where I:IntoIterator<Item=(S,f32,f32)>,S:AsRef<str> { for (p,x,z) in iter { self.spawn(p.as_ref(),x,z,&[]); } }
        pub fn from_world_map<M:WorldMapSource>(map:&M)->Self { let mut world=Self::new(); world.spawn_batch_records(map.entity_records()); world }
        pub fn run_stress_benchmark(entity_count:usize,ticks:usize,queries_per_tick:usize)->BenchReport {
            let mut w=Self::new(); let a=w.intern_tag("combat");let b=w.intern_tag("player");let c=w.intern_tag("hostile");let mut seed=0x9e3779b97f4a7c15u64;
            fn rnd(s:&mut u64)->f32 { let mut v=*s; v^=v<<13; v^=v>>7; v^=v<<17; *s=v; (v as u32) as f32/u32::MAX as f32 }
            for i in 0..entity_count { let x=(rnd(&mut seed)-0.5)*1600.;let z=(rnd(&mut seed)-0.5)*1600.;let mut mask=a;if i%2==0 {mask|=b;} if i%3==0 {mask|=c;} let id=w.spawn("stress",x,z,&[]);let j=w.index[&id];w.tag_masks[j]=mask;w.vel_x[j]=(rnd(&mut seed)-0.5)*2.;w.vel_z[j]=(rnd(&mut seed)-0.5)*2.;w.grid.insert(id,x,z,mask); }
            let mut durations=Vec::with_capacity(ticks);let mut hits=0usize;let mut out=Vec::new();let start=std::time::Instant::now();
            for _ in 0..ticks { let t=std::time::Instant::now();w.step(1.0/30.0);for _ in 0..queries_per_tick {let x=(rnd(&mut seed)-0.5)*1600.;let z=(rnd(&mut seed)-0.5)*1600.;w.grid.query_radius_into(x,z,36.,a,c,&mut out);hits=hits.wrapping_add(out.len());}durations.push(t.elapsed().as_secs_f64()*1000.); }
            std::hint::black_box(hits); let total=start.elapsed().as_secs_f64()*1000.;durations.sort_by(|a,b|a.total_cmp(b));let avg=if ticks==0 {0.} else {total/ticks as f64};let p99=if ticks==0 {0.} else {durations[((ticks as f64*0.99).ceil() as usize).saturating_sub(1).min(ticks-1)]};BenchReport{entity_count,ticks,total_ms:total,avg_tick_ms:avg,p99_tick_ms:p99,equivalent_tps:if avg>0. {1000./avg}else{0.},queries_executed:ticks.saturating_mul(queries_per_tick),total_hits:hits}
        }
        pub fn entity_position(&self,id:u32)->Option<(f32,f32,f32)> { self.index.get(&id).filter(|i|self.alive[**i]).map(|i|(self.pos_x[*i],self.pos_y[*i],self.pos_z[*i])) }
        pub fn tick(&self)->u64 { self.tick }
        pub fn set_position(&mut self,id:u32,x:f32,z:f32) { if let Some(&i)=self.index.get(&id) {if self.alive[i] {let(ox,oz)=(self.pos_x[i],self.pos_z[i]);self.pos_x[i]=x;self.pos_z[i]=z;self.grid.update(id,ox,oz,x,z,self.tag_masks[i]);}} }
        pub fn add_tag(&mut self,id:u32,tag:&str) { let bit=self.intern_tag(tag);if let Some(&i)=self.index.get(&id) {if self.alive[i] {self.tag_masks[i]|=bit;self.grid.update(id,self.pos_x[i],self.pos_z[i],self.pos_x[i],self.pos_z[i],self.tag_masks[i]);}} }
        pub fn has_tag(&self,id:u32,tag:&str)->bool { self.index.get(&id).map(|i|self.alive[*i] && self.tags.bits.get(tag).map(|b|self.tag_masks[*i]&*b!=0).unwrap_or(false)).unwrap_or(false) }
    }
    #[derive(Debug,Clone,serde::Serialize,serde::Deserialize)] pub struct BenchReport { pub entity_count:usize,pub ticks:usize,pub total_ms:f64,pub avg_tick_ms:f64,pub p99_tick_ms:f64,pub equivalent_tps:f64,pub queries_executed:usize,pub total_hits:usize }
}

pub mod lua_host {
    use super::{ScriptProvider,SimError};
    use super::world::SimWorld;
    use mlua::{Lua,UserData,UserDataFields,UserDataMethods,Value,Table};
    use std::sync::{Arc,Mutex};
    fn normalize_script_path(path:&str)->Vec<String> {
        let path = path.trim_start_matches('/').replace('\\', "/");
        if path.ends_with(".lua") {
            let with_prefix = if path.starts_with("scripts/"){path.clone()}else{format!("scripts/{path}")};
            vec![with_prefix, path]
        } else {
            let module = if path.contains('/') { path } else { path.replace('.', "/") };
            let with_prefix = if module.starts_with("scripts/"){format!("{module}.lua")}else{format!("scripts/{module}.lua")};
            vec![with_prefix, format!("{module}.lua")]
        }
    }
    #[derive(Debug,Clone,serde::Serialize,serde::Deserialize)] pub struct LuaBootSummary { pub lua_version:String,pub loaded_official_scripts:Vec<String>,pub constants_world_tiles_count:usize,pub tuning_entries_count:usize,pub lua_spawned_entities:usize,pub worldsim_tile_ops_ok:bool }
    #[derive(Clone)] struct NativeEntity { id:u32, world:Arc<Mutex<SimWorld>>, x:f32,z:f32 }
    impl UserData for NativeEntity {
        fn add_fields<F:UserDataFields<Self>>(f:&mut F){
            f.add_field_method_get("GUID",|_,e|Ok(e.id));
            f.add_field_method_get("Transform",|_,e|Ok(e.clone()));
        }
        fn add_methods<M:UserDataMethods<Self>>(m:&mut M) {
            m.add_method("AddTag",|_,e,t:String| {e.world.lock().unwrap().add_tag(e.id,&t);Ok(())});
            m.add_method("HasTag",|_,e,t:String|Ok(e.world.lock().unwrap().has_tag(e.id,&t)));
            m.add_method("GetTransform",|_,e,()|Ok(e.clone()));
            m.add_method("SetPosition",|_,e,(x,_y,z):(f32,f32,f32)|{e.world.lock().unwrap().set_position(e.id,x,z);Ok(())});
            m.add_method("GetWorldPosition",|_,e,()|{let(x,y,z)=e.world.lock().unwrap().entity_position(e.id).unwrap_or((e.x,0.,e.z));Ok((x,y,z))});
        }
    }
    struct TheSim { world:Arc<Mutex<SimWorld>>, provider:Arc<dyn ScriptProvider> }
    impl UserData for TheSim { fn add_methods<M:UserDataMethods<Self>>(m:&mut M) {
        m.add_method("CreateEntity",|_,s,()|{let id=s.world.lock().unwrap().spawn("lua_entity",0.,0.,&[]);Ok(NativeEntity{id,world:s.world.clone(),x:0.,z:0.})});
        m.add_method("FindEntities",|lua,s,(x,_y,z,r,must,cant,_any):(f32,f32,f32,f32,Option<Table>,Option<Table>,Option<Table>)|{
            let read=|t:Option<Table>|->mlua::Result<Vec<String>>{let mut v=vec![];if let Some(t)=t{for x in t.sequence_values::<String>(){v.push(x?);}}Ok(v)};
            let a=read(must)?; let b=read(cant)?; let c=read(_any)?; let aa:Vec<&str>=a.iter().map(String::as_str).collect(); let bb:Vec<&str>=b.iter().map(String::as_str).collect(); let cc:Vec<&str>=c.iter().map(String::as_str).collect();
            let ids=s.world.lock().unwrap().find_entities_any(x,z,r,&aa,&bb,&cc); let out=lua.create_table()?;
            for(i,id)in ids.iter().enumerate(){out.raw_set(i+1,NativeEntity{id:*id,world:s.world.clone(),x,z})?;} Ok(out)
        });
        m.add_method("GetTick",|_,s,()|Ok(s.world.lock().unwrap().tick())); m.add_method("GetTickTime",|_,_,()|Ok(1.0/30.0)); m.add_method("GetRealTime",|_,_,()|Ok(0.0));
        m.add_method("FileExists",|_,s,path:String|Ok(s.provider.file_exists(&path)||normalize_script_path(&path).into_iter().any(|candidate|s.provider.file_exists(&candidate)))); m.add_method("PersistentStringExists",|_,_,_:String|Ok(false)); m.add_method("SetPersistentString",|_,_,(_path,_value):(String,String)|Ok(()));
        m.add_method("GetLightAtPoint",|_,_,(_x,_y,_z):(f32,f32,f32)|Ok((1.0,1.0,1.0,1.0))); m.add_method("GetGroundTile",|_,_,(_x,_z):(f32,f32)|Ok(0));
        m.add_method("GetEntitiesInRadius",|lua,s,args:mlua::Variadic<f32>|{let (x,z,r)=match args.as_slice(){[x,_y,z,r,..]=> (*x,*z,*r),[x,z,r,..]=> (*x,*z,*r),_=> (0.0,0.0,0.0)};let ids=s.world.lock().unwrap().find_entities(x,z,r,&[],&[]);let t=lua.create_table()?;for(i,id)in ids.iter().enumerate(){t.raw_set(i+1,NativeEntity{id:*id,world:s.world.clone(),x,z})?;}Ok(t)});
    }}
    struct WorldSim { tiles:Arc<Mutex<std::collections::HashMap<(i32,i32),i32>>>, size:Arc<Mutex<(i32,i32)>> }
    impl UserData for WorldSim {fn add_methods<M:UserDataMethods<Self>>(m:&mut M){m.add_method("SetWorldSize",|_,s,(w,h):(i32,i32)|{*s.size.lock().unwrap()=(w,h);Ok(())});m.add_method("GetWorldSize",|_,s,()|Ok(*s.size.lock().unwrap()));m.add_method("SetTile",|_,s,(x,y,t):(i32,i32,i32)|{s.tiles.lock().unwrap().insert((x,y),t);Ok(())});m.add_method("GetTile",|_,s,(x,y):(i32,i32)|Ok(*s.tiles.lock().unwrap().get(&(x,y)).unwrap_or(&0)));m.add_method("GetVisualTileAtPosition",|_,s,(x,y):(f32,f32)|{let key=(x.floor() as i32,y.floor() as i32);Ok(*s.tiles.lock().unwrap().get(&key).unwrap_or(&0))});m.add_method("ReserveTile",|_,_,(_x,_y):(f32,f32)|Ok(true));m.add_method("GenerateSessionIdentifier",|_,_,()|Ok("opendst-headless"));m.add_method("LuaPrint",|_,_,_:mlua::MultiValue|Ok(()));m.add_method("ResetAll",|_,s,()|{s.tiles.lock().unwrap().clear();Ok(())});}}
    pub struct LuaHost { lua:Lua, provider:Arc<dyn ScriptProvider>, world:Arc<Mutex<SimWorld>> }
    impl LuaHost {
        pub fn new(provider:Arc<dyn ScriptProvider>)->Result<Self,SimError>{let lua=unsafe{Lua::unsafe_new()};let world=Arc::new(Mutex::new(SimWorld::new()));let globals=lua.globals();globals.set("PLATFORM","WIN32_STEAM")?;globals.set("BRANCH","release")?;globals.set("CONFIGURATION","PRODUCTION")?;globals.set("APP_VERSION","768999")?;globals.set("APP_BUILD_DATE","2026-12-24")?;globals.set("APP_BUILD_TIME","00:00:00")?;globals.set("APP_REGION","US")?;globals.set("APP_ARCHITECTURE","x64")?;globals.set("RUN_GLOBAL_INIT",true)?;globals.set("SHOWLOG",false)?;globals.set("CHEATS_ENABLED",false)?;globals.set("ENCODE_SAVES",true)?;globals.set("TheSim",TheSim{world:world.clone(),provider:provider.clone()})?;let tiles=Arc::new(Mutex::new(std::collections::HashMap::new()));let size=Arc::new(Mutex::new((0,0)));globals.set("WorldSim",WorldSim{tiles,size})?;
            let net=lua.create_table()?;net.set("GetIsServer",lua.create_function(|_,_:mlua::MultiValue|Ok(true))?)?;net.set("GetIsMasterSimulation",lua.create_function(|_,_:mlua::MultiValue|Ok(true))?)?;net.set("IsDedicated",lua.create_function(|_,_:mlua::MultiValue|Ok(true))?)?;net.set("GetServerGameMode",lua.create_function(|_,_:mlua::MultiValue|Ok("survival"))?)?;globals.set("TheNet",net)?;let inv=lua.create_table()?;inv.set("CheckOwnership",lua.create_function(|_,_:mlua::MultiValue|Ok(false))?)?;globals.set("TheInventory",inv)?;globals.set("TheShard",lua.create_table()?)?;
            let loader_provider=provider.clone();let package:Table=globals.get("package")?;let assetpath=lua.create_table()?;let root_entry=lua.create_table()?;root_entry.set("path","")?;assetpath.raw_set(1,root_entry)?;package.set("assetpath",assetpath)?;let loaders:Table=package.get("loaders")?;let loader=lua.create_function(move |lua,path:String|{
                for candidate in normalize_script_path(&path) { if let Ok(src)=loader_provider.read_script(&candidate) { let function=lua.load(&src).set_name(candidate.as_str()).into_function()?; return Ok(Value::Function(function)); } }
                Ok(Value::Nil)
            })?;loaders.raw_set(1,loader)?;
            let load_provider=provider.clone();globals.set("kleiloadlua",lua.create_function(move |lua,path:String|{
                for candidate in normalize_script_path(&path) { if let Ok(src)=load_provider.read_script(&candidate) { let function=lua.load(&src).set_name(candidate.as_str()).into_function()?; return Ok(Value::Function(function)); } }
                Ok(Value::Nil)
            })?)?;
            for name in ["softresolvefilepath","resolvefilepath"] {
                let resolve_provider=provider.clone(); globals.set(name,lua.create_function(move |_,path:String|{
                    for candidate in normalize_script_path(&path) { if resolve_provider.read_script(&candidate).is_ok(){ return Ok(Some(candidate)); } }
                    Ok(None::<String>)
                })?)?;
            }
            let exists_provider=provider.clone();globals.set("kleifileexists",lua.create_function(move |_,path:String|{Ok(exists_provider.file_exists(&path)||normalize_script_path(&path).into_iter().any(|candidate|exists_provider.file_exists(&candidate)))})?)?;
            for name in ["print","nolineprint"]{globals.set(name,lua.create_function(|_,_:mlua::MultiValue|Ok(()))?)?;}
            globals.set("utf8char",lua.create_function(|_,cp:u32|Ok(char::from_u32(cp).map(|c|c.to_string()).unwrap_or_default()))?)?;
            globals.set("utf8strlen",lua.create_function(|_,s:String|Ok(s.chars().count()))?)?;
            globals.set("utf8substr",lua.create_function(|_,(s,i,j):(String,isize,Option<isize>)|{let chars:Vec<char>=s.chars().collect();let len=chars.len() as isize;let s_idx=(if i<0{(len+i).max(0)}else{(i-1).max(0)}) as usize;let e_idx=match j{Some(v)=>(if v<0{(len+v+1).max(0)}else{v.max(0)}) as usize,None=>chars.len()};Ok(if s_idx>=chars.len()||s_idx>=e_idx{String::new()}else{chars[s_idx..e_idx.min(chars.len())].iter().collect()})})?)?;
            globals.set("utf8strtoupper",lua.create_function(|_,s:String|Ok(s.to_uppercase()))?)?;
            globals.set("utf8strtolower",lua.create_function(|_,s:String|Ok(s.to_lowercase()))?)?;
            globals.set("hash",lua.create_function(|_,s:String|{let mut h:u32=0;for b in s.bytes(){let c=b.to_ascii_lowercase() as u32;h=c.wrapping_add(h.wrapping_shl(6)).wrapping_add(h.wrapping_shl(16)).wrapping_sub(h);}Ok(h)})?)?;
            globals.set("smallhash",lua.create_function(|_,s:String|{let mut h:u32=0;for b in s.bytes(){let c=b.to_ascii_lowercase() as u32;h=c.wrapping_add(h.wrapping_shl(6)).wrapping_add(h.wrapping_shl(16)).wrapping_sub(h);}Ok(h)})?)?;
            globals.set("GetTime",lua.create_function(|_,()|Ok(0.0f64))?)?;
            globals.set("GetTimeReal",lua.create_function(|_,()|Ok(0.0f64))?)?;
            globals.set("GetTick",lua.create_function(|_,()|Ok(0u64))?)?;
            globals.set("GetTickTime",lua.create_function(|_,()|Ok(1.0f64/30.0))?)?;
            globals.set("IsConsole",lua.create_function(|_,()|Ok(false))?)?;
            globals.set("IsNotConsole",lua.create_function(|_,()|Ok(true))?)?;
            globals.set("IsSteam",lua.create_function(|_,()|Ok(true))?)?;
            globals.set("IsRail",lua.create_function(|_,()|Ok(false))?)?;
            globals.set("IsPS4",lua.create_function(|_,()|Ok(false))?)?;
            globals.set("IsXB1",lua.create_function(|_,()|Ok(false))?)?;
            globals.set("IsNX",lua.create_function(|_,()|Ok(false))?)?;
            globals.set("IsWin32",lua.create_function(|_,()|Ok(true))?)?;
            globals.set("IsLinux",lua.create_function(|_,()|Ok(false))?)?;
            globals.set("IsOSX",lua.create_function(|_,()|Ok(false))?)?;
            globals.set("Asset",lua.create_function(|lua,(atype,file,param):(String,String,Option<Value>)|{let t=lua.create_table()?;t.set("type",atype)?;t.set("file",file)?;if let Some(p)=param{t.set("param",p)?;}Ok(t)})?)?;
            Ok(Self{lua,provider,world}) }
        pub fn new_with_provider(provider:Arc<dyn ScriptProvider>)->Result<Self,SimError>{Self::new(provider)}
        pub fn new_with_vfs(provider:Arc<dyn ScriptProvider>)->Result<Self,SimError> { Self::new(provider) }
        pub fn boot_official_core_scripts(&mut self)->Result<LuaBootSummary,SimError>{let names=["scripts/strict.lua","scripts/class.lua","scripts/constants.lua","scripts/tuning.lua","scripts/vecutil.lua","scripts/util.lua","scripts/tiledefs.lua"];let mut loaded=vec![];for n in names{let src=self.provider.read_script(n)?;self.lua.load(&src).set_name(n).exec()?;loaded.push(n.to_owned());}
            let globals=self.lua.globals();let count_table=|v:Value|->usize{match v{Value::Table(t)=>t.pairs::<Value,Value>().filter(|x|x.is_ok()).count(),_=>0}};let constants=count_table(globals.get("WORLD_TILES").unwrap_or(Value::Nil));let tuning=count_table(globals.get("TUNING").unwrap_or(Value::Nil));
            let check=self.lua.load("local Probe=Class(function(self) self.entity=TheSim:CreateEntity() end); local entities={}; for i=1,10 do local e=Probe().entity; e.Transform:SetPosition(12,0,12); e:AddTag('opendst_probe'); entities[i]=e end; local found=TheSim:FindEntities(12,0,12,1,{'opendst_probe'},nil,nil); WorldSim:SetWorldSize(64,64); WorldSim:SetTile(3,4,7); return #found, WorldSim:GetTile(3,4)").eval::<(usize,i32)>()?;let lua_spawned_entities=check.0;let worldsim_tile_ops_ok=check.1==7;
            Ok(LuaBootSummary{lua_version:"Lua 5.1".into(),loaded_official_scripts:loaded,constants_world_tiles_count:constants,tuning_entries_count:tuning,lua_spawned_entities,worldsim_tile_ops_ok}) }
        pub fn lua(&self)->&Lua{&self.lua}
        pub fn world(&self)->Arc<Mutex<SimWorld>>{self.world.clone()}
    }
}

#[cfg(test)] mod tests {
 use super::{spatial::SpatialGrid2D,world::SimWorld};
 #[test] fn morton_basic(){assert_eq!(super::spatial::morton_encode_2d(1,0),1);assert_eq!(super::spatial::morton_encode_2d(0,1),2);}
 #[test] fn spatial_matches_bruteforce(){let mut g=SpatialGrid2D::new(5.);let mut ents=Vec::new();let mut seed=7u64;fn r(s:&mut u64)->f32{let mut v=*s;v^=v<<13;v^=v>>7;v^=v<<17;*s=v;(v as u32)as f32/u32::MAX as f32}for id in 0..1000{let(x,z)=(r(&mut seed)*200.-100.,r(&mut seed)*200.-100.);let t=(r(&mut seed)*256.)as u64;ents.push((id,x,z,t));g.insert(id,x,z,t);}let mut out=Vec::new();for _ in 0..100{let(cx,cz,rad)=(r(&mut seed)*200.-100.,r(&mut seed)*200.-100.,r(&mut seed)*35.);let(m,c)=((r(&mut seed)*256.)as u64,(r(&mut seed)*256.)as u64);g.query_radius_into(cx,cz,rad,m,c,&mut out);let mut got=out.clone();got.sort_unstable();let mut want:Vec<_>=ents.iter().filter(|(_,x,z,t)|*t&m==m&&*t&c==0&&(*x-cx).powi(2)+(*z-cz).powi(2)<=rad*rad).map(|e|e.0).collect();want.sort_unstable();assert_eq!(got,want);}}
 #[test] fn world_spawn_remove(){let mut w=SimWorld::new();let id=w.spawn("test",-4.,2.,&["a"]);assert_eq!(w.find_entities(-4.,2.,1.,&["a"],&[]),vec![id]);assert!(w.despawn(id));assert_eq!(w.entity_count(),0);}
 #[test] fn benchmarks_release_scenarios(){for (n,t,q) in [(4662,200,500),(50000,100,200)]{let b=SimWorld::run_stress_benchmark(n,t,q);println!("entities={} avg_tick_ms={:.3} p99_tick_ms={:.3} equivalent_tps={:.2} total_hits={}",n,b.avg_tick_ms,b.p99_tick_ms,b.equivalent_tps,b.total_hits);assert_eq!(b.queries_executed,t*q);assert!(b.total_hits>0);}}
 #[test] fn official_scripts_zip_if_present(){let Ok(install)=opendst_vfs::DstInstallation::discover() else {println!("正版 DST 未发现，跳过集成实证");return;};let vfs=std::sync::Arc::new(opendst_vfs::VirtualFs::open(install).unwrap());let mut host=super::lua_host::LuaHost::new(vfs).unwrap();let s=host.boot_official_core_scripts().unwrap();println!("loaded={:?} world_tiles={} tuning={} spawned={}",s.loaded_official_scripts,s.constants_world_tiles_count,s.tuning_entries_count,s.lua_spawned_entities);assert!(s.loaded_official_scripts.iter().any(|v|v=="scripts/class.lua"));assert!(s.loaded_official_scripts.iter().any(|v|v=="scripts/constants.lua"));assert!(s.loaded_official_scripts.iter().any(|v|v=="scripts/tuning.lua"));assert!(s.loaded_official_scripts.iter().any(|v|v=="scripts/tiledefs.lua"));assert!(s.loaded_official_scripts.len()>=7);assert!(s.constants_world_tiles_count>=50);assert!(s.tuning_entries_count>=500);assert!(s.lua_spawned_entities>=10);assert!(s.worldsim_tile_ops_ok);}
}
