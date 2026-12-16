//! Device probe, performance tiers, and the adaptive resolution controller.
use crate::settings::Preset;

#[derive(Clone, Debug, Default)]
pub struct DeviceInfo {
    pub model: String, pub soc: String, pub android_sdk: u32,
    pub ram_mb: u64, pub cores: usize,
    pub gpu: String, pub backend: String, pub gpu_type: String,
    pub max_texture: u32, pub refresh_hz: f32, pub screen: (u32, u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tier { Low, Medium, High }
impl Tier { pub fn name(self) -> &'static str { match self { Tier::Low => "Low", Tier::Medium => "Medium", Tier::High => "High" } } }

/// What the app does to stay smooth on this device.
#[derive(Clone, Copy, Debug)]
pub struct Profile { pub tier: Tier, pub scale_start: f32, pub scale_min: f32, pub scale_max: f32, pub target_fps: f32, pub max_tris: usize, pub max_objects: usize, pub overlay_verts: usize }

pub fn parse_meminfo_mb(text: &str) -> Option<u64> {
    text.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kb| kb / 1024)
}

#[cfg(target_os = "android")]
fn prop(name: &str) -> String {
    std::process::Command::new("getprop").arg(name).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

pub fn probe(adapter: &wgpu::AdapterInfo, limits: &wgpu::Limits, refresh_hz: Option<f32>, screen: (u32, u32)) -> DeviceInfo {
    #[cfg(target_os = "android")]
    let (model, soc, sdk) = (prop("ro.product.model"), { let p = prop("ro.board.platform"); if p.is_empty() { prop("ro.hardware") } else { p } }, prop("ro.build.version.sdk").parse().unwrap_or(0));
    #[cfg(not(target_os = "android"))]
    let (model, soc, sdk) = ("desktop".to_string(), String::new(), 0u32);
    DeviceInfo {
        model, soc, android_sdk: sdk,
        ram_mb: std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| parse_meminfo_mb(&t)).unwrap_or(8192),
        cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        gpu: adapter.name.clone(), backend: format!("{:?}", adapter.backend), gpu_type: format!("{:?}", adapter.device_type),
        max_texture: limits.max_texture_dimension_2d, refresh_hz: refresh_hz.unwrap_or(60.0), screen,
    }
}

/// Rough GPU class from its name: -2 entry-level, +1 flagship, 0 unknown/mid.
fn gpu_bias(name: &str) -> i32 {
    let n = name.to_lowercase();
    let adreno = n.split("adreno").nth(1).map(|r| r.chars().filter(|c| c.is_ascii_digit()).take(3).collect::<String>()).unwrap_or_default();
    if ["mali-t", "mali-g31", "mali-g51", "mali-g52", "mali-g57 mc1", "powervr", "videocore", "llvmpipe", "swiftshader"].iter().any(|k| n.contains(k)) { return -2; }
    if matches!(adreno.as_str(), "504" | "505" | "506" | "508" | "509" | "510" | "512" | "530" | "540" | "610" | "612" | "613" | "615" | "616" | "618") { return -2; }
    if ["mali-g710", "mali-g715", "mali-g720", "mali-g78", "immortalis", "apple", "xclipse", "rtx", "radeon rx"].iter().any(|k| n.contains(k)) { return 1; }
    if adreno.starts_with('7') || matches!(adreno.as_str(), "650" | "660" | "670" | "680") { return 1; }
    0
}

pub fn classify(d: &DeviceInfo) -> Tier {
    if d.gpu_type == "Cpu" { return Tier::Low; } // software renderer
    let mut score: i32 = match d.ram_mb { 0..=3071 => 0, 3072..=5119 => 1, 5120..=8191 => 2, 8192..=11263 => 3, _ => 4 };
    score += if d.cores >= 8 { 1 } else { 0 };
    score += match d.gpu_type.as_str() { "DiscreteGpu" => 3, "IntegratedGpu" => 1, _ => 0 };
    score += gpu_bias(&d.gpu);
    if d.backend == "Gl" { score -= 1; }
    if d.max_texture > 0 && d.max_texture < 8192 { score -= 1; }
    if d.android_sdk != 0 && d.android_sdk < 28 { score -= 1; }
    match score { i32::MIN..=1 => Tier::Low, 2..=5 => Tier::Medium, _ => Tier::High }
}

pub fn profile_for(tier: Tier, refresh_hz: f32) -> Profile {
    let refresh = refresh_hz.clamp(30.0, 120.0);
    match tier {
        Tier::Low => Profile { tier, scale_start: 0.6, scale_min: 0.4, scale_max: 0.75, target_fps: 30.0f32.min(refresh), max_tris: 120_000, max_objects: 300, overlay_verts: 1_500 },
        Tier::Medium => Profile { tier, scale_start: 0.85, scale_min: 0.5, scale_max: 1.0, target_fps: 60.0f32.min(refresh), max_tris: 400_000, max_objects: 1_000, overlay_verts: 6_000 },
        Tier::High => Profile { tier, scale_start: 1.0, scale_min: 0.6, scale_max: 1.0, target_fps: refresh.min(120.0), max_tris: 1_500_000, max_objects: 3_000, overlay_verts: 30_000 },
    }
}

pub fn resolve(preset: Preset, d: &DeviceInfo) -> Profile {
    let tier = match preset { Preset::Auto => classify(d), Preset::Low => Tier::Low, Preset::Medium => Tier::Medium, Preset::High => Tier::High };
    profile_for(tier, d.refresh_hz)
}

/// Dynamic resolution: lowers the render scale when FPS stays under target, raises it slowly when there is headroom.
pub struct Perf { pub scale: f32, pub fps: f32, pub ms: f32, min: f32, max: f32, target: f32, acc: f32, frames: u32, bad: u32, good: u32 }
impl Perf {
    pub fn new(p: &Profile) -> Perf { Perf { scale: p.scale_start, fps: 0.0, ms: 0.0, min: p.scale_min, max: p.scale_max, target: p.target_fps, acc: 0.0, frames: 0, bad: 0, good: 0 } }
    pub fn retune(&mut self, p: &Profile) { self.min = p.scale_min; self.max = p.scale_max; self.target = p.target_fps; self.scale = self.scale.clamp(self.min, self.max); }
    /// Call once per frame with the frame time in seconds. Returns a new scale when it should change.
    pub fn tick(&mut self, dt: f32) -> Option<f32> {
        self.acc += dt; self.frames += 1;
        self.ms = self.ms * 0.9 + dt * 1000.0 * 0.1;
        if self.acc < 1.0 { return None; }
        self.fps = self.frames as f32 / self.acc;
        let fps = self.fps;
        self.acc = 0.0; self.frames = 0;
        if fps < self.target * 0.85 { self.bad += 1; self.good = 0; } else if fps > self.target * 0.95 { self.good += 1; self.bad = 0; } else { self.bad = 0; self.good = 0; }
        if self.bad >= 2 && self.scale > self.min + 1e-3 { self.bad = 0; self.scale = (self.scale - 0.1).max(self.min); return Some(self.scale); }
        if self.good >= 6 && self.scale < self.max - 1e-3 { self.good = 0; self.scale = (self.scale + 0.05).min(self.max); return Some(self.scale); }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dev(ram: u64, cores: usize, gpu_type: &str, backend: &str, gpu: &str) -> DeviceInfo {
        DeviceInfo { ram_mb: ram, cores, gpu_type: gpu_type.into(), backend: backend.into(), gpu: gpu.into(), max_texture: 16384, android_sdk: 33, refresh_hz: 60.0, ..Default::default() }
    }

    #[test]
    fn classifies_typical_devices() {
        assert_eq!(classify(&dev(2048, 4, "IntegratedGpu", "Vulkan", "Mali-G52")), Tier::Low);         // entry phone
        assert_eq!(classify(&dev(4096, 8, "IntegratedGpu", "Vulkan", "Mali-G52 MC2")), Tier::Low);     // budget 4 GB
        assert_eq!(classify(&dev(6144, 8, "IntegratedGpu", "Vulkan", "Adreno (TM) 619")), Tier::Medium); // mid-range
        assert_eq!(classify(&dev(8192, 8, "IntegratedGpu", "Vulkan", "Mali-G76")), Tier::Medium);
        assert_eq!(classify(&dev(12288, 8, "IntegratedGpu", "Vulkan", "Adreno (TM) 740")), Tier::High); // flagship
        assert_eq!(classify(&dev(32768, 16, "DiscreteGpu", "Vulkan", "NVIDIA RTX 4070")), Tier::High);
        assert_eq!(classify(&dev(32768, 16, "Cpu", "Vulkan", "llvmpipe")), Tier::Low);                 // software rendering
        assert_eq!(classify(&dev(6144, 8, "IntegratedGpu", "Gl", "Adreno (TM) 619")), Tier::Medium);
        assert_eq!(profile_for(Tier::Low, 120.0).target_fps, 30.0);
        assert_eq!(profile_for(Tier::High, 120.0).target_fps, 120.0);
    }
    #[test]
    fn meminfo_parse() { assert_eq!(parse_meminfo_mb("MemTotal:        5933384 kB\nMemFree: 1 kB"), Some(5794)); }

    #[test]
    fn adaptive_scale_drops_then_recovers() {
        let p = profile_for(Tier::Medium, 60.0);
        let mut perf = Perf::new(&p);
        let start = perf.scale;
        let mut changes = vec![];
        for _ in 0..(20 * 6) { if let Some(s) = perf.tick(1.0 / 20.0) { changes.push(s); } } // 20 fps for 6 s
        assert!(!changes.is_empty() && perf.scale < start, "should drop: {changes:?}");
        let low = perf.scale;
        for _ in 0..(60 * 20) { perf.tick(1.0 / 60.0); } // 60 fps for 20 s
        assert!(perf.scale > low && perf.scale <= p.scale_max, "should recover: {low} -> {}", perf.scale);
        for _ in 0..(20 * 60) { perf.tick(1.0 / 20.0); }
        assert!(perf.scale >= p.scale_min - 1e-3);
    }
}
