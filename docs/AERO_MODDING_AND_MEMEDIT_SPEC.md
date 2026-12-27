# AERO Güvenli Modlama ve Sandbox Bellek Editleme Mimarisi (`use modding` & `use memedit`)

AERO, oyun motorları, simülasyonlar ve modlanabilir masaüstü uygulamaları için **doğrudan native x86_64 makine koduna derlenen**, yetki (capability) tabanlı ve tamamen **sandbox izoleli** bir modlama + bellek editleme mimarisi sunar.

---

## 1. Güvenlik Modeli (Neden Güvenli?)

| İlke | Nasıl Sağlanır? |
|---|---|
| **Harici Süreç İzolasyonu** | Dış OS süreçlerinin belleğine (`ReadProcessMemory`, `WriteProcessMemory`, DLL enjeksiyonu) **kesinlikle erişmez**. (`process.exe_path` yalnızca salt-okunur `PROCESS_QUERY_LIMITED_INFORMATION` ile dosya yolu sorgular.) `modding` ve `memedit` yalnızca uygulamanın kendi açtığı state'ler, kendi ayırdığı sandbox buffer'lar ve yerel kayıt (`.sav`/`.dat`) dosyaları üzerinde çalışır. |
| **Opt-In State Kaydı & Clamping** | Host uygulama, modlara açmak istediği alanları `modding.expose_*` ile açıkça tanımlar; `min..max` aralığı ve `writable` (RW/RO) kilidi runtime tarafından zorlanır. |
| **Yetki (Capability) Sandbox'ı** | Her mod kayıt sırasında yalnızca onaylanan yetkileri alır: `state:read`, `state:write`, `event:hook`, `event:emit`, `mem:read`, `mem:write`, `patch:apply`. Yetkisiz her işlem engellenir ve denetim kaydına (`audit_log`) işlenir. |
| **Derleme Zamanı Hook ABI Kontrolü** | `modding.on`, `modding.on_notify` ve `modding.on_filter` fonksiyonlarına yanlış imzalı callback verilmesi derleme aşamasında `E301`/`E302` hatasıyla reddedilir. |
| **Atomik Snapshot, Diff, Undo ve `.bak`** | Hem state değişiklikleri hem bellek yazmaları anlık snapshot ile geri alınabilir (`rollback_state`, `restore`, `undo`), dosya kaydederken otomatik `.bak` yedeği oluşturulabilir. |

---

## 2. `use modding` — Güvenli Modlama SDK'sı

### 2.1. Host State Kaydı
- `modding.expose_int(key, val, min, max, writable) -> bool`
- `modding.expose_float(key, val, min, max, writable) -> bool`
- `modding.expose_bool(key, val, writable) -> bool`
- `modding.expose_str(key, val, writable) -> bool`
- `modding.has_state(key) -> bool`
- `modding.get_int(key) -> int64` / `get_float` / `get_bool` / `get_str`
- `modding.set_int(key, val) -> bool` / `set_float` / `set_bool` / `set_str`
- `modding.list_states() -> string`

### 2.2. Mod Kaydı & Sandbox Yönetimi
- `modding.register_mod(id, name, version, author, perms_csv) -> bool`
- `modding.enable_mod(id, enabled) -> bool` / `is_enabled(id) -> bool`
- `modding.mod_count() -> int64` / `list_mods() -> string`
- `modding.require_mod(id) -> bool` (bağımlılık kontrolü)
- `modding.begin_mod(id) -> bool` / `end_mod()` / `active_mod() -> string`
- `modding.has_permission(id, perm) -> bool`

### 2.3. Native Olay ve Öncelikli Filtre Boru Hattı
- `modding.on(event, fn(val: int) -> void) -> int64`
- `modding.on_notify(event, fn() -> void) -> int64`
- `modding.on_filter(hook, priority: int32, fn(val: int) -> int) -> int64`
- `modding.unhook(hook_id) -> bool`
- `modding.emit(event, payload) -> int64`
- `modding.emit_notify(event) -> int64`
- `modding.emit_filter(hook, initial_val) -> int64`

### 2.4. Atomik Geri Alma, `.amod` Yama Yükleyici ve Denetim Kaydı
- `modding.snapshot_state() -> int64` / `rollback_state(snap_id) -> bool`
- `modding.load_patch_file(path) -> bool` (kod çalıştırmadan bildirimci `.amod` dosyası uygular; `strict = true` iken tek bir ihlal olursa atomik geri alır!)
- `modding.audit_log() -> string` / `violation_count() -> int64` / `clear_audit()` / `reset()`

---

## 3. `use memedit` — Sandbox Bellek & Kayıt Dosyası Editörü

### 3.1. Sandbox Buffer ve Güvenli Dosya I/O
- `memedit.alloc(size) -> int64` (maks. 256 MiB sınır korumalı, sıfırlanmış buffer)
- `memedit.load_file(path) -> int64`
- `memedit.save_file(buf, path, make_backup: bool) -> bool` (`make_backup=true` ise önce `.bak` yedeği alır)
- `memedit.size(buf) -> int64` / `free(buf)`
- `memedit.set_readonly(buf, ro: bool)` / `is_readonly(buf) -> bool`
- `memedit.sha256(buf) -> string`

### 3.2. Sınır Kontrollü Tip Güvenli Okuma / Yazma (Little-Endian)
- `memedit.read_u8 / read_i32 / read_i64 / read_f32 / read_f64 / read_str`
- `memedit.write_u8 / write_i32 / write_i64 / write_f32 / write_f64 / write_str`
- `memedit.patch_bytes(buf, off, "DE AD BE EF") -> bool`
- `memedit.hex_dump(buf, off, len) -> string`

### 3.3. Çok Aşamalı Değer & AOB Wildcard Pattern Tarayıcı
- `memedit.scan_i32(buf, target) -> int64`
- `memedit.scan_i64(buf, target) -> int64`
- `memedit.scan_f32(buf, target, eps) -> int64`
- `memedit.scan_f64(buf, target, eps) -> int64`
- `memedit.scan_pattern(buf, "41 45 ?? 4F 00 ??") -> int64`
- `memedit.next_scan_i32(scan, target) -> int64`
- `memedit.next_scan_changed(scan) -> int64` / `next_scan_unchanged` / `next_scan_increased` / `next_scan_decreased`
- `memedit.scan_count(scan) -> int64` / `scan_get(scan, idx) -> int64` / `scan_free(scan)`

### 3.4. Snapshot, Byte Diff ve Undo Yığını
- `memedit.snapshot(buf) -> int64` / `restore(buf, snap) -> bool` / `snapshot_free(snap)`
- `memedit.diff_count(buf, snap) -> int64` / `diff_summary(buf, snap) -> string`
- `memedit.undo(buf) -> bool` / `undo_depth(buf) -> int64`

---

## 4. Örnek Kod

Tam çalışan native örneğe bak: [safe_modding_demo.ar](../examples/safe_modding_demo.ar) ve [balance_boost.amod](../examples/balance_boost.amod).
