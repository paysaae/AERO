const vscode = require("vscode");
const cp = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const crypto = require("crypto");
const { computeSmartInlinePrediction } = require("./aero_predictor");

const AERO_KEYWORDS = [
  "function", "fn", "kernel", "driver", "interrupt", "packed", "asm", "impl", "type", "export", "extern", "set", "const", "self",
  "if", "elif", "else", "is", "guard", "defer", "while", "until", "loop", "repeat", "for", "in", "step", "match", "as",
  "return", "break", "continue", "struct", "enum", "module", "connect", "use", "unsafe",
  "and", "or", "not", "true", "false", "null",
  "print", "input", "typeof", "sizeof", "assert", "min", "max", "abs", "len", "array_new", "is_null", "has_value",
  "poke8", "poke16", "poke32", "poke64", "peek8", "peek16", "peek32", "peek64"
];

const AERO_TYPES = [
  "int", "int8", "int16", "int32", "int64",
  "uint8", "uint16", "uint32", "uint64",
  "float32", "float64", "bool", "char", "string", "byte", "void"
];

const STD_MEMBERS = {
  math: ["sqrt(x: float64) -> float64", "sin(x: float64) -> float64", "cos(x: float64) -> float64", "tan(x: float64) -> float64", "abs(x: float64) -> float64", "floor(x: float64) -> float64", "ceil(x: float64) -> float64", "round(x: float64) -> float64", "pow(a: float64, b: float64) -> float64", "pow_int(base: int64, exp: int64) -> int64", "min(a: float64, b: float64) -> float64", "max(a: float64, b: float64) -> float64", "log(x: float64) -> float64", "exp(x: float64) -> float64", "clamp(x: float64, lo: float64, hi: float64) -> float64", "lerp(a, b, t) -> float64", "sign(x: float64) -> float64", "pi() -> float64", "e() -> float64", "abs_int(x: int64) -> int64", "min_int(a: int64, b: int64) -> int64", "max_int(a: int64, b: int64) -> int64", "gcd(a: int64, b: int64) -> int64", "lcm(a: int64, b: int64) -> int64"],
  time: ["now_ms() -> int64", "now_sec() -> int64", "perf_ns() -> int64", "sleep_ms(ms: int64) -> void"],
  random: ["seed(s: int64) -> void", "int() -> int64", "range(min: int64, max: int64) -> int64", "float() -> float64"],
  string: ["len(s: string) -> int64", "concat(a: string, b: string) -> string", "equals(a: string, b: string) -> bool", "contains(hay: string, needle: string) -> bool", "starts_with(s: string, pfx: string) -> bool", "ends_with(s: string, sfx: string) -> bool", "replace(s: string, from: string, to: string) -> string", "pop_char(s: string) -> string", "split_left(s: string, sep: string) -> string", "split_right(s: string, sep: string) -> string", "repeat(s: string, n: int64) -> string", "reverse(s: string) -> string", "substring(s: string, start: int64, len: int64) -> string", "index_of(s: string, needle: string) -> int64", "char_at(s: string, idx: int64) -> string", "to_int(s: string) -> int64", "to_float(s: string) -> float64", "from_int(x: int64) -> string", "from_float(x: float64) -> string", "upper(s: string) -> string", "lower(s: string) -> string", "trim(s: string) -> string"],
  filesystem: ["exists(path: string) -> bool", "read_text(path: string) -> string", "write_text(path: string, text: string) -> bool", "append_text(path: string, text: string) -> bool", "create_file(path: string) -> bool", "delete_file(path: string) -> bool", "create_dir(path: string) -> bool", "list_dir(path: string) -> string", "file_size(path: string) -> int64", "copy_file(src: string, dst: string) -> bool"],
  system: ["os_name() -> string", "arch() -> string", "cwd() -> string", "env_get(key: string) -> string", "read_line(prompt: string) -> string", "exec(cmd: string) -> string", "args() -> string", "platform_info() -> string", "cpu_count() -> int64", "exit(code: int32) -> void"],
  memory: ["get(process_name: string) -> bool", "pid() -> int64", "is_running() -> bool", "status() -> string", "info() -> string"],
  process: ["exists(name: string) -> bool", "exists_pid(pid: int64) -> bool", "name_by_pid(pid: int64) -> string", "exe_path(pid: int64) -> string", "is_protected(pid: int64, name: string) -> bool", "current_pid() -> int64", "list() -> string", "start(cmd: string, args: string) -> int64"],
  ui: ["begin(title: string) -> void", "run() -> void", "window(title: string) { ... }", "size(w: int32, h: int32) -> void", "background(hex: string) -> void", "at(x: int32, y: int32, w: int32, h: int32) -> void", "text(msg: string) -> int64", "heading(msg: string) -> int64", "btn(label: string, callback: fn() -> void) -> int64", "button(label: string) { ... }", "input(placeholder: string) -> int64", "checkbox(label: string) -> int64", "slider(min: int32, max: int32, init: int32) -> int64", "progress(percent: int32) -> int64", "dropdown(items_csv: string) -> int64", "panel(title: string, w: int32, h: int32) -> int64", "tabs(names_csv: string) -> int64", "image(bmp_path: string, w: int32, h: int32) -> int64", "listbox(w: int32, h: int32) -> int64", "textarea(text: string, w: int32, h: int32) -> int64", "listbox_clear(id: int64) -> void", "listbox_add(id: int64, text: string) -> void", "listbox_selected(id: int64) -> int64", "listbox_select(id: int64, idx: int32) -> void", "dropdown_index(id: int64) -> int64", "menu(label: string) -> void", "row() -> void", "column() -> void", "input_value(id: int64) -> string", "slider_value(id: int64) -> int64", "checkbox_value(id: int64) -> bool", "set_text(id: int64, text: string) -> void", "set_progress(id: int64, pct: int32) -> void", "set_visible(id: int64, visible: bool) -> void", "set_color(id: int64, hex: string) -> void", "on_init(callback: fn() -> void) -> void", "set_timer(interval_ms: int32, callback: fn() -> void) -> void", "state_set(key: string, val: int64) -> void", "state_get(key: string) -> int64", "state_set_str(key: string, val: string) -> void", "state_get_str(key: string) -> string", "clipboard_set(text: string) -> bool", "clipboard_get() -> string"],
  collections: ["map_new() -> int64", "map_set(m, k, v)", "map_get(m, k) -> string", "map_has(m, k) -> bool", "map_remove(m, k) -> bool", "map_len(m) -> int64", "map_free(m)", "set_new() -> int64", "set_add(s, v)", "set_has(s, v) -> bool", "set_remove(s, v) -> bool", "set_len(s) -> int64", "queue_new() -> int64", "queue_push(q, v)", "queue_pop(q) -> int64", "queue_len(q) -> int64", "stack_new() -> int64", "stack_push(s, v)", "stack_pop(s) -> int64", "stack_len(s) -> int64", "list_new() -> int64", "list_push_back(l, v)", "list_push_front(l, v)", "list_pop_front(l) -> int64", "list_len(l) -> int64", "heap_new() -> int64", "heap_push(h, v)", "heap_pop(h) -> int64", "heap_len(h) -> int64"],
  json: ["parse_valid(text: string) -> bool", "get_string(json: string, key: string) -> string", "get_int(json: string, key: string) -> int64", "get_bool(json: string, key: string) -> bool", "object_new() -> int64", "object_set_str(obj, k, v)", "object_set_int(obj, k, v)", "object_to_string(obj) -> string", "object_free(obj)"],
  thread: ["spawn(fn_ref) -> int64", "join(handle: int64)", "current_id() -> int64", "sleep_ms(ms: int64)", "atomic_new(init: int64) -> int64", "atomic_add(id: int64, delta: int64) -> int64", "atomic_load(id: int64) -> int64", "atomic_store(id: int64, val: int64)"],
  network: ["tcp_listen(addr: string) -> int64", "tcp_accept(listener: int64) -> int64", "tcp_connect(addr: string) -> int64", "tcp_send(sock: int64, data: string) -> int64", "tcp_recv(sock: int64, max_bytes: int64) -> string", "tcp_close(handle: int64)", "http_get(url: string) -> string", "http_post(url: string, body: string) -> string"],
  database: ["open(path: string) -> int64", "put(db, k, v) -> bool", "get(db, k) -> string", "has(db, k) -> bool", "delete(db, k) -> bool", "count(db) -> int64", "save(db) -> bool", "close(db)"],
  graphics: ["window(title: string, w: int32, h: int32) -> int64", "is_open(win: int64) -> bool", "present(win: int64)", "close(win: int64)", "mouse_x(win: int64) -> int32", "mouse_y(win: int64) -> int32", "mouse_down(win: int64) -> bool", "poll_chars(win: int64) -> string", "canvas_new(w: int32, h: int32) -> int64", "clear(c, hex)", "clear_rgb(c, r, g, b)", "set_pixel(c, x, y, hex)", "set_pixel_rgb(c, x, y, r, g, b)", "fill_rect(c, x, y, w, h, hex)", "draw_rect(c, x, y, w, h, hex)", "draw_circle(c, cx, cy, r, hex)", "draw_line(c, x0, y0, x1, y1, hex)", "draw_text(c, x, y, text, hex)", "save_bmp(c, path) -> bool", "canvas_free(c)"],
  keyboard: ["is_key_down(vk: int32) -> bool"],
  mouse: ["x() -> int32", "y() -> int32", "is_left_down() -> bool", "is_right_down() -> bool"],
  hardware: ["cpu_cores() -> int64", "total_ram_mb() -> int64", "avail_ram_mb() -> int64", "arch() -> string"],
  audio: ["write_sine_wav(path: string, freq_hz: float64, duration_ms: int32) -> bool", "beep(freq_hz: int32, duration_ms: int32) -> bool"],
  debug: ["assert(cond: bool, message: string)"],
  crypto: ["sha256(text: string) -> string", "fnv1a(text: string) -> int64", "base64_encode(text: string) -> string", "base64_decode(b64: string) -> string", "hex_encode(text: string) -> string", "hex_decode(hex: string) -> string", "uuid_v4() -> string"],
  modding: ["expose_int(key: string, val: int64, min: int64, max: int64, writable: bool) -> bool", "expose_float(key: string, val: float64, min: float64, max: float64, writable: bool) -> bool", "expose_bool(key: string, val: bool, writable: bool) -> bool", "expose_str(key: string, val: string, writable: bool) -> bool", "has_state(key: string) -> bool", "get_int(key: string) -> int64", "get_float(key: string) -> float64", "get_bool(key: string) -> bool", "get_str(key: string) -> string", "set_int(key: string, val: int64) -> bool", "set_float(key: string, val: float64) -> bool", "set_bool(key: string, val: bool) -> bool", "set_str(key: string, val: string) -> bool", "list_states() -> string", "register_mod(id: string, name: string, version: string, author: string, perms_csv: string) -> bool", "enable_mod(id: string, enabled: bool) -> bool", "is_enabled(id: string) -> bool", "mod_count() -> int64", "list_mods() -> string", "require_mod(id: string) -> bool", "begin_mod(id: string) -> bool", "end_mod() -> void", "active_mod() -> string", "has_permission(id: string, perm: string) -> bool", "on(event: string, cb: fn(int) -> void) -> int64", "on_notify(event: string, cb: fn() -> void) -> int64", "on_filter(hook: string, priority: int32, cb: fn(int) -> int) -> int64", "unhook(hook_id: int64) -> bool", "emit(event: string, payload: int64) -> int64", "emit_notify(event: string) -> int64", "emit_filter(hook: string, initial: int64) -> int64", "snapshot_state() -> int64", "rollback_state(snap_id: int64) -> bool", "load_patch_file(path: string) -> bool", "audit_log() -> string", "violation_count() -> int64", "clear_audit() -> void", "reset() -> void"],
  memedit: ["alloc(size: int64) -> int64", "load_file(path: string) -> int64", "save_file(buf: int64, path: string, make_backup: bool) -> bool", "size(buf: int64) -> int64", "set_readonly(buf: int64, ro: bool) -> void", "is_readonly(buf: int64) -> bool", "sha256(buf: int64) -> string", "free(buf: int64) -> void", "read_u8(buf: int64, off: int64) -> int64", "read_i16(buf: int64, off: int64) -> int64", "read_u16(buf: int64, off: int64) -> int64", "read_i32(buf: int64, off: int64) -> int64", "read_u32(buf: int64, off: int64) -> int64", "read_i64(buf: int64, off: int64) -> int64", "read_f32(buf: int64, off: int64) -> float64", "read_f64(buf: int64, off: int64) -> float64", "read_str(buf: int64, off: int64, max_len: int64) -> string", "read_utf16(buf: int64, off: int64, max_chars: int64) -> string", "read_typed(buf: int64, off: int64, type_name: string) -> string", "write_u8(buf: int64, off: int64, val: int64) -> bool", "write_i16(buf: int64, off: int64, val: int64) -> bool", "write_u16(buf: int64, off: int64, val: int64) -> bool", "write_i32(buf: int64, off: int64, val: int64) -> bool", "write_u32(buf: int64, off: int64, val: int64) -> bool", "write_i64(buf: int64, off: int64, val: int64) -> bool", "write_f32(buf: int64, off: int64, val: float64) -> bool", "write_f64(buf: int64, off: int64, val: float64) -> bool", "write_str(buf: int64, off: int64, text: string) -> bool", "write_utf16(buf: int64, off: int64, text: string) -> bool", "write_typed(buf: int64, off: int64, type_name: string, val_str: string) -> bool", "patch_bytes(buf: int64, off: int64, hex: string) -> bool", "hex_dump(buf: int64, off: int64, len: int64) -> string", "scan_typed(buf: int64, type_name: string, val_str: string) -> int64", "next_scan_typed(scan: int64, type_name: string, val_str: string) -> int64", "apply_all(buf: int64, scan: int64, type_name: string, val_str: string) -> int64", "scan_all_values(buf: int64, val_str: string) -> int64", "scan_unknown_init(buf: int64, width: int64) -> int64", "scan_u8(buf: int64, target: int64) -> int64", "scan_i16(buf: int64, target: int64) -> int64", "scan_u16(buf: int64, target: int64) -> int64", "scan_i32(buf: int64, target: int64) -> int64", "scan_i32_parallel(buf: int64, target: int64, threads: int64) -> int64", "scan_i64(buf: int64, target: int64) -> int64", "scan_i64_parallel(buf: int64, target: int64, threads: int64) -> int64", "scan_f32(buf: int64, target: float64, eps: float64) -> int64", "scan_f64(buf: int64, target: float64, eps: float64) -> int64", "scan_str(buf: int64, text: string) -> int64", "scan_utf16(buf: int64, text: string) -> int64", "scan_pattern(buf: int64, pattern: string) -> int64", "scan_pattern_parallel(buf: int64, pattern: string, threads: int64) -> int64", "scan_pointer(buf: int64, target_off: int64, max_delta: int64, ptr_width: int64) -> int64", "resolve_chain(buf: int64, base_off: int64, offsets_csv: string, ptr_width: int64) -> int64", "next_scan_u8(scan: int64, target: int64) -> int64", "next_scan_i16(scan: int64, target: int64) -> int64", "next_scan_u16(scan: int64, target: int64) -> int64", "next_scan_i32(scan: int64, target: int64) -> int64", "next_scan_i64(scan: int64, target: int64) -> int64", "next_scan_f32(scan: int64, target: float64, eps: float64) -> int64", "next_scan_f64(scan: int64, target: float64, eps: float64) -> int64", "next_scan_changed(scan: int64) -> int64", "next_scan_unchanged(scan: int64) -> int64", "next_scan_increased(scan: int64) -> int64", "next_scan_decreased(scan: int64) -> int64", "scan_count(scan: int64) -> int64", "scan_get(scan: int64, idx: int64) -> int64", "scan_get_type(scan: int64, idx: int64) -> string", "scan_format_row(scan: int64, idx: int64) -> string", "scan_free(scan: int64) -> void", "freeze_add(buf: int64, off: int64, type_name: string, val_str: string, label: string) -> int64", "freeze_remove(freeze_id: int64) -> bool", "freeze_set_enabled(freeze_id: int64, enabled: bool) -> bool", "freeze_tick() -> int64", "freeze_count() -> int64", "freeze_list() -> string", "freeze_clear() -> void", "watch_add(buf: int64, off: int64, size: int64, label: string) -> int64", "watch_remove(watch_id: int64) -> bool", "watch_set_tag(tag: string) -> void", "watch_clear_tag() -> void", "watch_hit_count(watch_id: int64) -> int64", "watch_summary(watch_id: int64) -> string", "watch_log(watch_id: int64) -> string", "watch_reset(watch_id: int64) -> void", "watch_list() -> string", "watch_clear() -> void", "to_hex(val: int64) -> string", "parse_hex(text: string) -> int64", "eval_formula(expr: string, current: float64) -> float64", "eval_condition(expr: string, current: float64) -> bool", "snapshot(buf: int64) -> int64", "restore(buf: int64, snap: int64) -> bool", "diff_count(buf: int64, snap: int64) -> int64", "diff_summary(buf: int64, snap: int64) -> string", "undo(buf: int64) -> bool", "undo_depth(buf: int64) -> int64", "snapshot_free(snap: int64) -> void"],
  pe: ["open(path: string) -> int64", "is_valid(h: int64) -> bool", "is_64(h: int64) -> bool", "machine(h: int64) -> int64", "subsystem(h: int64) -> int64", "entry_rva(h: int64) -> int64", "image_base(h: int64) -> int64", "section_count(h: int64) -> int64", "section_name(h: int64, idx: int64) -> string", "section_va(h: int64, idx: int64) -> int64", "section_size(h: int64, idx: int64) -> int64", "import_count(h: int64) -> int64", "import_dll(h: int64, idx: int64) -> string", "import_func(h: int64, idx: int64) -> string", "export_count(h: int64) -> int64", "export_name(h: int64, idx: int64) -> string", "export_rva(h: int64, idx: int64) -> int64", "branch_calls(h: int64) -> int64", "branch_jmps(h: int64) -> int64", "summary(h: int64) -> string", "close(h: int64) -> void"],
  cpu: ["hlt()", "cli()", "sti()", "nop()", "pause()", "io_wait()", "reboot()", "rdtsc() -> uint64", "read_cr0() -> uint64", "read_cr2() -> uint64", "read_cr3() -> uint64", "write_cr3(pml4: uint64)", "out8(port: uint16, val: uint8)", "in8(port: uint16) -> uint8", "out16(port: uint16, val: uint16)", "in16(port: uint16) -> uint16", "out32(port: uint16, val: uint32)", "in32(port: uint16) -> uint32"],
  vga: ["clear(color: uint8)", "put_at(x: int32, y: int32, ch: byte, color: uint8)", "print_at(x: int32, y: int32, text: string, color: uint8)", "cursor(x: int32, y: int32)", "color(fg: uint8, bg: uint8) -> uint8"],
  serial: ["init()", "write_byte(b: uint8)", "print(text: string)", "println(text: string)"],
  ps2: ["has_key() -> bool", "read_scancode() -> uint8"],
  ai: ["gpt_new(d_model, n_heads, n_layers, ctx_len) -> int64", "gpt_add_pair(gpt, user_text, bot_text)", "gpt_load_dataset(gpt, path) -> int64", "gpt_build_vocab(gpt, target_vocab) -> int32", "gpt_set_lr(gpt, lr: float64)", "gpt_step(gpt, batch_size) -> float64", "gpt_train(gpt, steps, batch_size) -> float64", "gpt_reply(gpt, prompt, max_tokens, temp) -> string", "gpt_param_count(gpt) -> int64", "gpt_vocab_size(gpt) -> int32", "gpt_corpus_len(gpt) -> int64", "gpt_epoch(gpt) -> int64", "gpt_last_loss(gpt) -> float64", "gpt_save(gpt, path) -> bool", "gpt_load(path) -> int64", "gpt_draw_attention(gpt, win, x, y, w, h)", "gpt_free(gpt)", "llm_new(model: string, system_prompt: string) -> int64", "llm_chat(llm: int64, message: string) -> string", "llm_available(host_port: string) -> bool", "llm_set_host(llm, host_port)", "llm_clear(llm)", "llm_free(llm)", "mlp_new(in: int32, hidden: int32, out: int32) -> int64", "net_new() -> int64", "net_add_layer(net, in, out, act: string)", "mlp_set_lr(net, lr: float64)", "dataset_new(in, out) -> int64", "dataset_add(ds, x: float64[], y: float64[])", "dataset_add2_1(ds, x1, x2, y)", "dataset_len(ds) -> int64", "mlp_train(net, ds, epochs) -> float64", "mlp_step(net, ds) -> float64", "mlp_predict(net, x: float64[]) -> float64[]", "mlp_predict2(net, x1, x2) -> float64", "mlp_predict_class(net, x: float64[]) -> int64", "mlp_layer_count(net) -> int32", "mlp_layer_size(net, layer) -> int32", "mlp_weight(net, layer, from, to) -> float64", "mlp_activation(net, layer, neuron) -> float64", "draw_brain(net, win, x, y, w, h)", "mlp_save(net, path) -> bool", "mlp_load(path) -> int64", "mlp_free(net)", "evo_new(pop, in, h1, h2, h3, out) -> int64", "evo_think(evo, idx, x0, x1, x2, x3) -> float64", "evo_set_fitness(evo, idx, fit)", "evo_next_gen(evo, rate, scale) -> int32", "evo_neuron_count(evo) -> int32", "evo_synapse_count(evo) -> int64", "evo_generation(evo) -> int32", "evo_best_fitness(evo) -> float64", "evo_draw_brain(evo, idx, win, x, y, w, h)", "evo_free(evo)", "tensor_new(r, c) -> int64", "tensor_rand(r, c) -> int64", "tensor_set(t, r, c, val)", "tensor_get(t, r, c) -> float64", "tensor_matmul(a, b) -> int64", "tensor_add(a, b) -> int64", "tensor_relu(t) -> int64", "tensor_softmax(t) -> int64", "tensor_dot(a, b) -> float64", "tensor_cosine_sim(a, b) -> float64", "tensor_free(t)", "bot_new() -> int64", "bot_learn(bot, intent, example, reply)", "bot_train(bot)", "bot_reply(bot, msg) -> string", "bot_confidence(bot) -> float64", "bot_intent(bot) -> string", "bot_save(bot, path) -> bool", "bot_load(path) -> int64", "bot_free(bot)", "qlearn_new(states, actions, lr, gamma) -> int64", "qlearn_choose(agent, state, eps) -> int32", "qlearn_update(agent, state, action, reward, next)", "qlearn_best(agent, state) -> int32", "qlearn_free(agent)"]
};

const ARC_KEYS = {
  source: "Path to entry .ar AERO source file (required).",
  output: "Output PE binary path (.exe or .dll) (required).",
  file_type: "Binary format: \"exe\", \"dll\", \"sys\", \"obj\", or \"iso\" (required).",
  mode: "Application mode: \"console\", \"gui\", \"library\", \"driver\", \"kernel\"/\"os\", or \"object\".",
  icon: "Path to a valid Windows .ico file for EXE targets.",
  optimization: "Optimization mode: \"debug\", \"release\", or \"size\".",
  target: "Target triple: \"x86_64-pc-windows-msvc\" or \"x86_64-unknown-none-elf\" (for ISO).",
  include: "Additional module include directory or list of directories.",
  link: "Additional native libraries to link.",
  debug_info: "Emit debug symbols (true/false).",
  static_runtime: "Link AERO runtime statically (true/false).",
  lto: "Enable LLVM ThinLTO in release builds (true/false).",
  volume_label: "ISO 9660 volume label for bootable OS ISO builds (e.g. \"AERO_OS\")."
};

const SEMANTIC_LEGEND = new vscode.SemanticTokensLegend(["namespace", "type", "function", "keyword"], []);

// ============================================================================
// 1. COMPILER DISCOVERY (Works even before Windows/VS Code PATH restart!)
// ============================================================================

function findAeroExe() {
  const isTrusted = vscode.workspace.isTrusted !== false;
  const cfg = vscode.workspace.getConfiguration("aero");
  const custom = isTrusted ? cfg.get("compilerPath") : "";
  if (custom && fs.existsSync(custom)) return custom;

  if (isTrusted) {
    const folders = vscode.workspace.workspaceFolders || [];
    for (const f of folders) {
      for (const rel of ["target/release/aero.exe", "target/debug/aero.exe", "aero.exe"]) {
        const candidate = path.join(f.uri.fsPath, rel);
        if (fs.existsSync(candidate)) return candidate;
      }
    }
  }

  // Standard Windows NSIS / user-scope install locations
  const candidates = [];
  if (process.env.LOCALAPPDATA) {
    candidates.push(path.join(process.env.LOCALAPPDATA, "AERO", "aero.exe"));
  }
  if (process.env.USERPROFILE) {
    candidates.push(path.join(process.env.USERPROFILE, "AppData", "Local", "AERO", "aero.exe"));
  }
  if (process.env.ProgramFiles) {
    candidates.push(path.join(process.env.ProgramFiles, "AERO", "aero.exe"));
  }
  candidates.push("C:\\AERO\\aero.exe");

  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }

  return "aero";
}

function getAeroDir() {
  const exe = findAeroExe();
  if (path.isAbsolute(exe) && fs.existsSync(exe)) {
    return path.dirname(exe);
  }
  return null;
}

// ============================================================================
// 2. FILENAME-AWARE SMART CODE PREDICTOR (Turkish + English filenames)
// ============================================================================

function toPascalCase(str) {
  return str
    .replace(/[^a-zA-Z0-9]+/g, " ")
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1).toLowerCase())
    .join("") || "AeroApp";
}

function toSnakeCase(str) {
  return str
    .replace(/[^a-zA-Z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .toLowerCase() || "run_app";
}

function detectKnownProcessName(stemLower) {
  const knownApps = [
    ["chrome", "chrome.exe"],
    ["firefox", "firefox.exe"],
    ["edge", "msedge.exe"],
    ["discord", "Discord.exe"],
    ["spotify", "Spotify.exe"],
    ["notepad", "notepad.exe"],
    ["vscode", "Code.exe"],
    ["steam", "steam.exe"],
    ["explorer", "explorer.exe"],
    ["hl", "hl.exe"],
    ["cs", "hl.exe"]
  ];
  for (const [kw, exe] of knownApps) {
    if (stemLower.includes(kw)) return exe;
  }
  return "chrome.exe";
}

function getFilenamePrediction(document) {
  const fileName = path.basename(document.fileName || "main.ar");
  const ext = path.extname(fileName).toLowerCase();
  const stem = path.basename(fileName, ext);
  const lower = stem.toLowerCase();
  const title = toPascalCase(stem);
  const fnName = toSnakeCase(stem);

  // ARC build config predictions
  if (ext === ".arc") {
    if (/(gui|ui|win|pencere|app)/.test(lower)) {
      return {
        category: "GUI EXE (.arc)",
        namespaces: [],
        label: `GUI Uygulama Build (${fileName})`,
        detail: "Windows konsolsuz GUI EXE yapılandırması",
        code: [
          `source = "src/main.ar"`,
          `output = "build/${title}.exe"`,
          `file_type = "exe"`,
          `mode = "gui"`,
          `optimization = "release"`,
          `target = "x86_64-pc-windows-msvc"`
        ].join("\n") + "\n"
      };
    }
    if (/(dll|lib|kutuphane|mod)/.test(lower)) {
      return {
        category: "Native DLL (.arc)",
        namespaces: [],
        label: `C-ABI DLL Build (${fileName})`,
        detail: "Windows Native DLL kütüphane yapılandırması",
        code: [
          `source = "src/library.ar"`,
          `output = "build/${title}.dll"`,
          `file_type = "dll"`,
          `mode = "library"`,
          `optimization = "release"`,
          `target = "x86_64-pc-windows-msvc"`
        ].join("\n") + "\n"
      };
    }
    return {
      category: "Console EXE (.arc)",
      namespaces: [],
      label: `Console EXE Build (${fileName})`,
      detail: "Standart Windows x64 Console EXE yapılandırması",
      code: [
        `source = "src/main.ar"`,
        `output = "build/${title}.exe"`,
        `file_type = "exe"`,
        `mode = "console"`,
        `optimization = "release"`,
        `target = "x86_64-pc-windows-msvc"`
      ].join("\n") + "\n"
    };
  }

  // 1. AI / Machine Learning / Live Neural Brain Visualizer / Chatbot
  if (/(^ai$|_ai|ai_|yapay|zeka|neural|noron|neuron|mlp|bot|chatbot|asistan|model|train|egit|qlearn|tensor|brain|beyin|ml)/.test(lower)) {
    const isBot = /(bot|chatbot|asistan|sohbet)/.test(lower);
    return {
      category: isBot ? "Yapay Zeka Chatbot (ai.bot)" : "Canlı Yapay Sinir Ağı Beyni (ai + graphics)",
      namespaces: isBot ? ["ai"] : ["ai", "graphics", "time"],
      label: isBot ? `Eğitilebilir Chatbot AI (${fileName})` : `Canlı Nöron Ağı Görselleştirici (${fileName})`,
      detail: isBot
        ? "Dosya adından tahmin edildi: Türkçe/İngilizce TF-IDF + N-Gram intent chatbot"
        : "Dosya adından tahmin edildi: Canlı ekranda parlayan nöron noktaları & ağırlık çizgileri",
      code: isBot
        ? [
            `use ai`,
            ``,
            `function main():`,
            `    set bot = ai.bot_new()`,
            `    ai.bot_learn(bot, "selam", "merhaba selam hey", "Merhaba! Ben AERO ile yazilmis yerel yapay zekayim.")`,
            `    ai.bot_learn(bot, "durum", "nasilsin ne haber iyi misin", "Harikayim! Native x64 hizinda calisiyorum.")`,
            `    ai.bot_train(bot)`,
            `    set ans = ai.bot_reply(bot, "merhabalar")`,
            `    print(!"Yanit: !ans (Intent={ai.bot_intent(bot)})")`,
            `    ai.bot_free(bot)`
          ].join("\n") + "\n"
        : [
            `use ai`,
            `use graphics`,
            `use time`,
            ``,
            `function main():`,
            `    set net = ai.net_new()`,
            `    ai.net_add_layer(net, 2, 6, "tanh")`,
            `    ai.net_add_layer(net, 6, 4, "tanh")`,
            `    ai.net_add_layer(net, 4, 1, "sigmoid")`,
            `    ai.mlp_set_lr(net, 0.04)`,
            ``,
            `    set ds = ai.dataset_new(2, 1)`,
            `    ai.dataset_add2_1(ds, 0.0, 0.0, 0.0)`,
            `    ai.dataset_add2_1(ds, 0.0, 1.0, 1.0)`,
            `    ai.dataset_add2_1(ds, 1.0, 0.0, 1.0)`,
            `    ai.dataset_add2_1(ds, 1.0, 1.0, 0.0)`,
            ``,
            `    set win = graphics.window("${title} — AERO Live Neural Brain", 800, 480)`,
            `    set epoch = 0`,
            `    while graphics.is_open(win):`,
            `        set loss = ai.mlp_train(net, ds, 4)`,
            `        epoch += 4`,
            `        graphics.clear(win, "#070B14")`,
            `        graphics.draw_text(win, 20, 16, !"AERO NEURAL BRAIN | EPOCH !epoch", "#38BDF8")`,
            `        ai.draw_brain(net, win, 30, 60, 740, 390)`,
            `        graphics.present(win)`,
            `        time.sleep_ms(16)`,
            `    graphics.close(win)`
          ].join("\n") + "\n",
      snippets: [
        { label: `ai.draw_brain(net, win, 20, 60, 520, 400)`, detail: "Canlı nöron noktaları & ağırlık çizgilerini çiz" },
        { label: `ai.mlp_weight(net, 0, 0, 0)`, detail: "İki nöron arasındaki ağırlık değerini oku" },
        { label: `ai.mlp_activation(net, 1, 0)`, detail: "Nöronun anlık ateşleme değerini oku" }
      ]
    };
  }

  // 1b. Memory / Process / Chrome / PID
  if (/(chrome|pid|proc|process|memory|bellek|gorev|task|discord|notepad|spotify|hl|steam|monitor)/.test(lower)) {
    const exeName = detectKnownProcessName(lower);
    return {
      category: "Bellek & Süreç (memory/process)",
      namespaces: ["memory", "process"],
      label: `${exeName} PID Bulucu (${fileName})`,
      detail: `Dosya adından tahmin edildi: ${exeName} sürecinin PID bilgisini bulur`,
      code: [
        `use memory`,
        ``,
        `function main():`,
        `    if memory.get("${exeName}"):`,
        `        set pid = memory.pid()`,
        `        print(!"${exeName} PID: !pid")`,
        `        print(memory.info())`,
        `    else:`,
        `        print("${exeName} calismiyor.")`
      ].join("\n") + "\n",
      snippets: [
        { label: `memory.get("${exeName}")`, detail: "Hedef süreci bellekten bul" },
        { label: `set pid = memory.pid()`, detail: "Seçili sürecin PID değerini al" },
        { label: `print(process.list())`, detail: "Çalışan tüm süreçleri listele" }
      ]
    };
  }

  // 2. Native Win32 GUI / Window
  if (/(ui|gui|window|pencere|arayuz|form|panel|dashboard|uygulama|desktop)/.test(lower)) {
    return {
      category: "Native Win32 UI (ui)",
      namespaces: ["ui"],
      label: `Native Pencere Uygulaması (${title})`,
      detail: "Dosya adından tahmin edildi: DPI-duyarlı Win32 pencere + buton + giriş alanı",
      code: [
        `use ui`,
        ``,
        `function main():`,
        `    ui.window("${title}"):`,
        `        ui.size(640, 420)`,
        `        ui.background("#1E222A")`,
        `        ui.text("${title} — AERO Native UI")`,
        `        set name_input = ui.input("Adiniz")`,
        `        ui.button("Baslat"):`,
        `            print("Butona tiklandi!")`
      ].join("\n") + "\n",
      snippets: [
        { label: `ui.window("${title}") { }`, detail: "Native Win32 pencere oluştur" },
        { label: `ui.button("Tikla") { }`, detail: "Native tıklama callback butonu" },
        { label: `set sld = ui.slider(0, 100, 50)`, detail: "Win32 trackbar kaydırıcı" }
      ]
    };
  }

  // 3. Calculator / Math
  if (/(calc|hesap|math|mat|geo|vector|matrix|topla|carp)/.test(lower)) {
    return {
      category: "Matematik & Hesaplama (math)",
      namespaces: ["math"],
      label: `Hesap Makinesi / Matematik Modülü (${fileName})`,
      detail: "Dosya adından tahmin edildi: statik tipli matematik fonksiyonları",
      code: [
        `use math`,
        ``,
        `export fn add(a: int64, b: int64) -> int64 => a + b`,
        `export fn multiply(a: int64, b: int64) -> int64 => a * b`,
        ``,
        `function main():`,
        `    set sum = add(15, 27)`,
        `    set root = math.sqrt(144.0)`,
        `    print(!"Toplam=!sum, Karekok=!root")`
      ].join("\n") + "\n",
      snippets: [
        { label: `math.sqrt(144.0)`, detail: "Karekök hesapla" },
        { label: `math.pow(2.0, 10.0)`, detail: "Üs hesapla" }
      ]
    };
  }

  // 4. Network / Server / Client / TCP / Chat
  if (/(server|sunucu|client|istemci|tcp|net|network|socket|chat|sohbet|http|api)/.test(lower)) {
    const isClient = /(client|istemci)/.test(lower);
    return {
      category: isClient ? "TCP İstemci (network)" : "TCP Sunucu (network)",
      namespaces: ["network", "thread"],
      label: isClient ? `TCP İstemci (${fileName})` : `TCP Sunucu (${fileName})`,
      detail: "Dosya adından tahmin edildi: Native TCP soket iletişimi",
      code: isClient
        ? [
            `use network`,
            ``,
            `function main():`,
            `    set sock = network.tcp_connect("127.0.0.1:8080")`,
            `    if sock > 0:`,
            `        network.tcp_send(sock, "Merhaba AERO Sunucu!")`,
            `        set reply = network.tcp_recv(sock, 512)`,
            `        print(!"Sunucu yaniti: !reply")`,
            `        network.tcp_close(sock)`,
            `    else:`,
            `        print("Sunucuya baglanilamadi.")`
          ].join("\n") + "\n"
        : [
            `use network`,
            ``,
            `function main():`,
            `    set srv = network.tcp_listen("127.0.0.1:8080")`,
            `    if srv > 0:`,
            `        print("AERO TCP sunucusu 127.0.0.1:8080 uzerinde dinliyor...")`,
            `        set client = network.tcp_accept(srv)`,
            `        if client > 0:`,
            `            set req = network.tcp_recv(client, 512)`,
            `            print(!"Gelen: !req")`,
            `            network.tcp_send(client, "OK - AERO Server")`,
            `            network.tcp_close(client)`,
            `        network.tcp_close(srv)`
          ].join("\n") + "\n",
      snippets: [
        { label: `network.tcp_listen("127.0.0.1:8080")`, detail: "TCP portu dinle" },
        { label: `network.tcp_connect("127.0.0.1:8080")`, detail: "TCP sunucuya bağlan" }
      ]
    };
  }

  // 5. Database / Storage / Users
  if (/(db|database|veritabani|veri|store|kayit|user|kullanici|login|giris)/.test(lower)) {
    return {
      category: "Kalıcı Veritabanı (database)",
      namespaces: ["database"],
      label: `Gömülü Veritabanı (${fileName})`,
      detail: "Dosya adından tahmin edildi: kalıcı disk anahtar-değer deposu",
      code: [
        `use database`,
        ``,
        `function main():`,
        `    set db = database.open("${fnName}.aerodb")`,
        `    database.put(db, "username", "Alex")`,
        `    database.put(db, "role", "Admin")`,
        `    set user = database.get(db, "username")`,
        `    set total = database.count(db)`,
        `    print(!"Kullanici: !user, Toplam kayit: !total")`,
        `    database.close(db)`
      ].join("\n") + "\n",
      snippets: [
        { label: `database.open("data.aerodb")`, detail: "Kalıcı veritabanını aç" },
        { label: `database.put(db, "key", "value")`, detail: "Kayıt ekle/güncelle" }
      ]
    };
  }

  // 6. JSON / Config
  if (/(json|config|ayar|settings|parse)/.test(lower)) {
    return {
      category: "JSON İşleme (json)",
      namespaces: ["json"],
      label: `JSON Oluşturma & Okuma (${fileName})`,
      detail: "Dosya adından tahmin edildi: native JSON nesnesi ve doğrulama",
      code: [
        `use json`,
        ``,
        `function main():`,
        `    set obj = json.object_new()`,
        `    json.object_set_str(obj, "app", "${title}")`,
        `    json.object_set_int(obj, "version", 2)`,
        `    set text = json.object_to_string(obj)`,
        `    print(!"JSON: !text")`,
        `    json.object_free(obj)`
      ].join("\n") + "\n",
      snippets: [
        { label: `json.parse_valid(text)`, detail: "JSON metnini doğrula" },
        { label: `json.get_string(text, "key")`, detail: "JSON içinden string oku" }
      ]
    };
  }

  // 7. Graphics / Live Screen Drawing / Canvas / Game
  if (/(gfx|graphics|grafik|draw|ciz|ekran|screen|canvas|tuval|bmp|img|image|resim|pixel|game|oyun|render)/.test(lower)) {
    return {
      category: "Canlı Ekran Çizimi (graphics)",
      namespaces: ["graphics", "time"],
      label: `Canlı 2D Ekran Çizimi (${title})`,
      detail: "Dosya adından tahmin edildi: gerçek zamanlı Win32 çizim penceresi + 60 FPS döngü",
      code: [
        `use graphics`,
        `use time`,
        ``,
        `function main():`,
        `    set win = graphics.window("${title} — AERO Live Canvas", 640, 420)`,
        `    set x = 80`,
        `    set vx = 4`,
        `    while graphics.is_open(win):`,
        `        graphics.clear(win, "#0F172A")`,
        `        graphics.draw_text(win, 20, 20, "AERO LIVE SCREEN DRAWING", "#38BDF8")`,
        `        graphics.fill_rect(win, 40, 340, 560, 16, "#334155")`,
        `        graphics.draw_circle(win, x, 210, 32, "#F97316")`,
        `        graphics.draw_circle(win, graphics.mouse_x(win), graphics.mouse_y(win), 10, "#22C55E")`,
        `        graphics.present(win)`,
        `        x += vx`,
        `        if x > 580 or x < 60:`,
        `            vx = -vx`,
        `        time.sleep_ms(16)`,
        `    graphics.close(win)`
      ].join("\n") + "\n",
      snippets: [
        { label: `set win = graphics.window("AERO", 640, 420)`, detail: "Canlı Win32 çizim penceresi aç" },
        { label: `graphics.present(win)`, detail: "Çizilen kareyi ekrana bas" },
        { label: `graphics.draw_text(win, 20, 20, "AERO", "#FFFFFF")`, detail: "Ekrana piksel yazı çiz" }
      ]
    };
  }

  // 8. Audio / Sound / Music / WAV
  if (/(audio|ses|sound|wav|music|muzik|synth|beep|tone|nota)/.test(lower)) {
    return {
      category: "Ses & WAV Sentezleyici (audio)",
      namespaces: ["audio"],
      label: `WAV Ses Sentezleyici (${fileName})`,
      detail: "Dosya adından tahmin edildi: 44.1 kHz PCM WAV üretimi",
      code: [
        `use audio`,
        ``,
        `function main():`,
        `    audio.write_sine_wav("${fnName}.wav", 440.0, 400)`,
        `    audio.beep(440, 150)`,
        `    print("Ses dosyasi olusturuldu: ${fnName}.wav")`
      ].join("\n") + "\n",
      snippets: [
        { label: `audio.write_sine_wav("tone.wav", 440.0, 400)`, detail: "Sinüs dalga WAV dosyası üret" },
        { label: `audio.beep(440, 200)`, detail: "Sistem bip sesi çal" }
      ]
    };
  }

  // 9. Thread / Parallel / Benchmark
  if (/(thread|parallel|paralel|multi|worker|bench|hiz|perf|speed)/.test(lower)) {
    return {
      category: "Çoklu İş Parçacığı & Performans (thread/time)",
      namespaces: ["thread", "time"],
      label: `Paralel İş Parçacığı (${fileName})`,
      detail: "Dosya adından tahmin edildi: OS thread + nanosaniye zamanlayıcı",
      code: [
        `use thread`,
        `use time`,
        ``,
        `function worker():`,
        `    print(!"Worker thread ID: {thread.current_id()}")`,
        ``,
        `function main():`,
        `    set t0 = time.perf_ns()`,
        `    set t1 = thread.spawn(worker)`,
        `    set t2 = thread.spawn(worker)`,
        `    thread.join(t1)`,
        `    thread.join(t2)`,
        `    set elapsed_ms = (time.perf_ns() - t0) as float64 / 1000000.0`,
        `    print(!"Tamamlandi: !elapsed_ms ms")`
      ].join("\n") + "\n",
      snippets: [
        { label: `thread.spawn(worker)`, detail: "Yeni OS iş parçacığı başlat" },
        { label: `time.perf_ns()`, detail: "Yüksek hassasiyetli nanosaniye saat" }
      ]
    };
  }

  // 10. Filesystem / File / Log / Note
  if (/(file|dosya|fs|log|note|not|text|metin|read|write|oku|yaz)/.test(lower)) {
    return {
      category: "Dosya Sistemi (filesystem)",
      namespaces: ["filesystem"],
      label: `Dosya Okuma/Yazma (${fileName})`,
      detail: "Dosya adından tahmin edildi: dosya yazma ve okuma işlemleri",
      code: [
        `use filesystem`,
        ``,
        `function main():`,
        `    filesystem.write_text("${fnName}.txt", "AERO dosya icerigi")`,
        `    set content = filesystem.read_text("${fnName}.txt")`,
        `    print(!"Okunan: !content")`
      ].join("\n") + "\n",
      snippets: [
        { label: `filesystem.read_text("dosya.txt")`, detail: "Metin dosyasını oku" },
        { label: `add file to: ("yeni_dosya.txt")`, detail: "Güvenli dosya oluştur (üzerine yazmaz)" }
      ]
    };
  }

  // 11. Hardware / System / RAM / CPU
  if (/(hw|hardware|donanim|sys|system|sistem|ram|cpu|pc|info|bilgi)/.test(lower)) {
    return {
      category: "Donanım & Sistem Bilgisi (hardware/system)",
      namespaces: ["hardware", "system"],
      label: `Donanım & Sistem Telemetrisi (${fileName})`,
      detail: "Dosya adından tahmin edildi: CPU çekirdeği, RAM ve OS bilgisi",
      code: [
        `use hardware`,
        `use system`,
        ``,
        `function main():`,
        `    print(!"OS: {system.os_name()} ({hardware.arch()})")`,
        `    print(!"CPU Cekirdek: {hardware.cpu_cores()}")`,
        `    print(!"RAM: {hardware.avail_ram_mb()} / {hardware.total_ram_mb()} MB")`
      ].join("\n") + "\n",
      snippets: [
        { label: `hardware.total_ram_mb()`, detail: "Toplam fiziksel RAM (MB)" },
        { label: `hardware.cpu_cores()`, detail: "Mantıksal CPU çekirdek sayısı" }
      ]
    };
  }

  // 12. Keyboard / Mouse / Input
  if (/(key|keyboard|klavye|mouse|fare|input|click|tikla|cursor)/.test(lower)) {
    return {
      category: "Klavye & Fare Girişi (keyboard/mouse)",
      namespaces: ["keyboard", "mouse"],
      label: `Klavye & Fare Durumu (${fileName})`,
      detail: "Dosya adından tahmin edildi: anlık imleç konumu ve tuş okuma",
      code: [
        `use keyboard`,
        `use mouse`,
        ``,
        `function main():`,
        `    print(!"Fare konumu: ({mouse.x()}, {mouse.y()})")`,
        `    print(!"Sol tik: {mouse.is_left_down()}, ESC: {keyboard.is_key_down(27)}")`
      ].join("\n") + "\n",
      snippets: [
        { label: `mouse.x()`, detail: "Anlık fare X koordinatı" },
        { label: `keyboard.is_key_down(27)`, detail: "ESC tuşuna basılı mı?" }
      ]
    };
  }

  // 13. Collections / List / Map / Queue / Stack / Heap
  if (/(col|collection|list|liste|map|dict|set|queue|kuyruk|stack|yigin|heap|sort|sira)/.test(lower)) {
    return {
      category: "Veri Yapıları (collections)",
      namespaces: ["collections"],
      label: `Veri Yapıları (${fileName})`,
      detail: "Dosya adından tahmin edildi: HashMap, Queue, Stack, BinaryHeap",
      code: [
        `use collections`,
        ``,
        `function main():`,
        `    set m = collections.map_new()`,
        `    collections.map_set(m, "dil", "AERO")`,
        `    set val = collections.map_get(m, "dil")`,
        `    set count = collections.map_len(m)`,
        `    print(!"Deger: !val, Boyut: !count")`,
        `    collections.map_free(m)`
      ].join("\n") + "\n",
      snippets: [
        { label: `collections.map_new()`, detail: "Yeni HashMap oluştur" },
        { label: `collections.heap_new()`, detail: "Yeni Max-BinaryHeap oluştur" }
      ]
    };
  }

  // 14. DLL / Library / Module
  if (/(dll|lib|library|kutuphane|mod|module|plugin|export)/.test(lower)) {
    return {
      category: "Native DLL / Modül (export)",
      namespaces: [],
      label: `C-ABI Export Modülü (${fileName})`,
      detail: "Dosya adından tahmin edildi: dışa aktarılan native C-ABI fonksiyonları",
      code: [
        `export fn ${fnName}_add(a: int32, b: int32) -> int32 => a + b`,
        `export fn ${fnName}_mul(a: int32, b: int32) -> int32 => a * b`
      ].join("\n") + "\n",
      snippets: [
        { label: `export fn add(a: int32, b: int32) -> int32 => a + b`, detail: "DLL / Modül export fonksiyonu" }
      ]
    };
  }

  // 15. Hello / Main / Test / Demo
  if (/(hello|merhaba|selam|main|test|deneme|demo|start|baslangic)/.test(lower)) {
    return {
      category: "AERO Başlangıç Programı",
      namespaces: [],
      label: `Başlangıç Programı (${fileName})`,
      detail: "Dosya adından tahmin edildi: Hello AERO giriş noktası",
      code: [
        `function main():`,
        `    print("Hello from AERO!")`
      ].join("\n") + "\n",
      snippets: [
        { label: `print("Hello from AERO!")`, detail: "Ekrana yazdır" }
      ]
    };
  }

  // 16. Any custom filename — generate a clean domain-named struct + function!
  return {
    category: `Özel Modül (${title})`,
    namespaces: [],
    label: `${title} Şablonu (${fileName})`,
    detail: `Dosya adı '${fileName}' üzerinden otomatik struct ve fonksiyon tahmini`,
    code: [
      `struct ${title}:`,
      `    name: string`,
      `    value: int64`,
      ``,
      `function run_${fnName}(item: ${title}):`,
      `    print(!"[${title}] !item.name = !item.value")`,
      ``,
      `function main():`,
      `    set item = ${title} { name: "${title}", value: 1 }`,
      `    run_${fnName}(item)`
    ].join("\n") + "\n",
    snippets: [
      { label: `struct ${title}:`, detail: `${title} yapısı` },
      { label: `function run_${fnName}():`, detail: `${fnName} yardımcı fonksiyonu` }
    ]
  };
}

// ============================================================================
// 3. REAL-TIME RED ERROR DIAGNOSTICS (Exact token span + live as-you-type!)
// ============================================================================

function computeExactRange(document, lineIdx, colIdx) {
  const safeLine = Math.min(Math.max(0, lineIdx), Math.max(0, document.lineCount - 1));
  const lineText = document.lineAt(safeLine).text;
  const safeCol = Math.min(Math.max(0, colIdx), lineText.length);

  // Highlight the exact identifier/token starting at safeCol when possible
  let endCol = safeCol;
  if (safeCol < lineText.length) {
    const rest = lineText.slice(safeCol);
    const tok = rest.match(/^(?:[A-Za-z_][A-Za-z0-9_]*|\d+(?:\.\d+)?|"[^"]*"?|\S+)/);
    endCol = tok ? safeCol + Math.max(1, tok[0].length) : Math.min(lineText.length, safeCol + 1);
  } else if (lineText.length > 0) {
    // Error at end of line: underline the last non-space token so red squiggle is clearly visible
    const trimmed = lineText.trimEnd();
    const startFallback = Math.max(0, trimmed.length - 1);
    return new vscode.Range(safeLine, startFallback, safeLine, lineText.length);
  } else {
    return new vscode.Range(safeLine, 0, safeLine, 0);
  }

  return new vscode.Range(safeLine, safeCol, safeLine, Math.max(safeCol + 1, endCol));
}

function parseAeroDiagnostics(stderrText, document) {
  const results = [];
  const blocks = stderrText.split(/----------------------------------------/);
  for (const block of blocks) {
    const codeM = block.match(/AERO ERROR (E\d+)/);
    const lineM = block.match(/Line:\s*(\d+)/);
    const colM = block.match(/Column:\s*(\d+)/);
    const descM = block.match(/Description:\s*\r?\n([^\r\n]+)/);
    const suggM = block.match(/Suggestion:\s*\r?\n([^\r\n]+)/);
    if (codeM && lineM && colM && descM) {
      const line = Math.max(0, parseInt(lineM[1], 10) - 1);
      const col = Math.max(0, parseInt(colM[1], 10) - 1);
      const range = computeExactRange(document, line, col);
      const msg = `${codeM[1]}: ${descM[1].trim()}${suggM ? `\nÖneri: ${suggM[1].trim()}` : ""}`;
      const diag = new vscode.Diagnostic(range, msg, vscode.DiagnosticSeverity.Error);
      diag.code = codeM[1];
      diag.source = "AERO Compiler";
      results.push(diag);
    }
  }
  return results;
}

function runFastClientDiagnostics(document) {
  const diags = [];
  if (document.languageId !== "aero") return diags;
  for (let i = 0; i < document.lineCount; i++) {
    const line = document.lineAt(i).text;
    const stripped = line.replace(/\/\/.*$/, "");
    const showM = stripped.match(/\bshow\s*\(/);
    if (showM) {
      const idx = showM.index;
      const d = new vscode.Diagnostic(
        new vscode.Range(i, idx, i, idx + 4),
        "E002: 'show' AERO dilinde desteklenmez.\nÖneri: Bunun yerine 'print(...)' kullanın.",
        vscode.DiagnosticSeverity.Error
      );
      d.code = "E002";
      d.source = "AERO Studio";
      diags.push(d);
    }
    const oldDollar = stripped.match(/\$"/);
    if (oldDollar) {
      const idx = oldDollar.index;
      const d = new vscode.Diagnostic(
        new vscode.Range(i, idx, i, idx + 2),
        "E107: Eski $\"...\" sözdizimi AERO v0.5.0'da kaldırıldı.\nÖneri: Bunun yerine !\"...\" ve !degisken kullanın.",
        vscode.DiagnosticSeverity.Error
      );
      d.code = "E107";
      d.source = "AERO Studio";
      diags.push(d);
    }
  }
  return diags;
}

function formatAeroSource(text) {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  // Detect whether file uses brace-style `{ }` blocks or v0.5.0 brace-free indentation blocks
  const hasBlockBraces = lines.some((l) => /\{\s*(?:\/\/.*)?$/.test(l.trim()) || /^\}/.test(l.trim()));
  if (!hasBlockBraces) {
    // Preserve brace-free indentation structure: normalize tabs -> 4 spaces and strip trailing whitespace
    return lines.map((raw) => raw.replace(/\t/g, "    ").replace(/[ \t]+$/, "")).join("\n");
  }
  let indent = 0;
  const formatted = [];
  for (const raw of lines) {
    const trimmed = raw.trim();
    if (trimmed.startsWith("}") || trimmed.startsWith("]")) {
      indent = Math.max(0, indent - 1);
    }
    if (trimmed.length === 0) {
      formatted.push("");
    } else {
      formatted.push("    ".repeat(indent) + trimmed);
    }
    const opens = (trimmed.match(/\{/g) || []).length;
    const closes = (trimmed.match(/\}/g) || []).length;
    const adjustedCloses = trimmed.startsWith("}") ? closes - 1 : closes;
    indent = Math.max(0, indent + opens - adjustedCloses);
  }
  return formatted.join("\n");
}

class AeroProjectExplorer {
  constructor() {
    this._onDidChangeTreeData = new vscode.EventEmitter();
    this.onDidChangeTreeData = this._onDidChangeTreeData.event;
  }

  refresh() { this._onDidChangeTreeData.fire(); }
  getTreeItem(el) { return el; }

  async getChildren(element) {
    const root = vscode.workspace.workspaceFolders && vscode.workspace.workspaceFolders[0];
    if (!root) return [];

    if (!element) {
      return [
        new vscode.TreeItem("ARC Build Configs (.arc)", vscode.TreeItemCollapsibleState.Expanded),
        new vscode.TreeItem("AERO Source Files (.ar)", vscode.TreeItemCollapsibleState.Expanded)
      ];
    }

    const pattern = element.label.includes(".arc") ? "**/*.arc" : "**/*.ar";
    const uris = await vscode.workspace.findFiles(pattern, "**/target/**", 100);
    return uris.map((uri) => {
      const item = new vscode.TreeItem(vscode.workspace.asRelativePath(uri), vscode.TreeItemCollapsibleState.None);
      item.resourceUri = uri;
      item.command = { command: "vscode.open", title: "Open", arguments: [uri] };
      return item;
    });
  }
}

// ============================================================================
// 4. EXTENSION ACTIVATION
// ============================================================================

function activate(context) {
  // Automatically inject AERO install directory into ALL VS Code integrated terminals!
  const aeroDir = getAeroDir();
  if (aeroDir) {
    context.environmentVariableCollection.persistent = true;
    context.environmentVariableCollection.description = "Adds AERO Native Compiler (aero.exe) to VS Code integrated terminals.";
    context.environmentVariableCollection.prepend("PATH", aeroDir + path.delimiter);
  }

  const diagnostics = vscode.languages.createDiagnosticCollection("aero");
  context.subscriptions.push(diagnostics);

  const explorer = new AeroProjectExplorer();
  vscode.window.registerTreeDataProvider("aeroProjectExplorer", explorer);

  // Status Bar Run Button (just like Python extension!)
  const runStatusBtn = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 100);
  runStatusBtn.command = "aero.run";
  runStatusBtn.text = "$(play) Run AERO";
  runStatusBtn.tooltip = "Aktif .ar dosyasını AERO ile terminalde çalıştır (aero <dosya>)";
  context.subscriptions.push(runStatusBtn);

  function updateStatusBar() {
    const ed = vscode.window.activeTextEditor;
    if (ed && ed.document.languageId === "aero") {
      runStatusBtn.command = "aero.run";
      runStatusBtn.text = `$(play) Run ${path.basename(ed.document.fileName)}`;
      runStatusBtn.show();
    } else if (ed && ed.document.languageId === "aero-arc") {
      runStatusBtn.command = "aero.build";
      runStatusBtn.text = `$(tools) Build ${path.basename(ed.document.fileName)}`;
      runStatusBtn.show();
    } else {
      runStatusBtn.hide();
    }
  }
  updateStatusBar();
  context.subscriptions.push(vscode.window.onDidChangeActiveTextEditor(updateStatusBar));

  // Real-time compiler diagnostics (both saved files and live unsaved typing!)
  const liveCheckDir = path.join(os.tmpdir(), "aero_live_check");
  const debounceTimers = new Map();

  function runCheck(doc, isLiveEdit = false) {
    if (!doc || !["aero", "aero-arc"].includes(doc.languageId)) return;
    if (doc.uri.scheme !== "file" && doc.uri.scheme !== "untitled") return;

    const aeroExe = findAeroExe();
    const docText = doc.getText();
    const hasLocalConnect = /\bconnect\s*\(/.test(docText);

    // If unsaved edit without relative connect(...) imports, check live buffer via temp file!
    let targetFile = doc.uri.fsPath;
    let tempFile = null;
    if ((isLiveEdit && doc.isDirty && !hasLocalConnect) || doc.uri.scheme === "untitled") {
      try {
        fs.mkdirSync(liveCheckDir, { recursive: true });
        const ext = doc.languageId === "aero-arc" ? ".arc" : ".ar";
        const nonce = crypto.randomBytes(6).toString("hex");
        tempFile = path.join(liveCheckDir, `live_${nonce}${ext}`);
        fs.writeFileSync(tempFile, docText, "utf8");
        targetFile = tempFile;
      } catch (_) {
        tempFile = null;
      }
    } else if (isLiveEdit && doc.isDirty && hasLocalConnect) {
      // Multi-module unsaved file: give fast instant client checks until save
      const quick = runFastClientDiagnostics(doc);
      if (quick.length > 0) diagnostics.set(doc.uri, quick);
      return;
    }

    const cwd = doc.uri.scheme === "file" ? path.dirname(doc.uri.fsPath) : os.tmpdir();
    cp.execFile(aeroExe, ["check", targetFile], { cwd, timeout: 6000 }, (err, _stdout, stderr) => {
      if (tempFile) {
        try { fs.unlinkSync(tempFile); } catch (_) {}
      }
      if (stderr && stderr.includes("AERO ERROR")) {
        const parsed = parseAeroDiagnostics(stderr, doc);
        if (parsed.length > 0) {
          diagnostics.set(doc.uri, parsed);
          return;
        }
      }
      if (err && (!stderr || !stderr.includes("AERO ERROR"))) {
        // Fallback client checks if aero.exe wasn't found
        const quick = runFastClientDiagnostics(doc);
        diagnostics.set(doc.uri, quick);
        return;
      }
      diagnostics.delete(doc.uri);
    });
  }

  function scheduleLiveCheck(doc) {
    if (!doc || !["aero", "aero-arc"].includes(doc.languageId)) return;
    const key = doc.uri.toString();
    if (debounceTimers.has(key)) clearTimeout(debounceTimers.get(key));
    debounceTimers.set(
      key,
      setTimeout(() => {
        debounceTimers.delete(key);
        runCheck(doc, true);
      }, 300)
    );
  }

  // Immediately check all already-open AERO tabs when extension activates!
  for (const openDoc of vscode.workspace.textDocuments) {
    runCheck(openDoc, false);
  }

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument((doc) => runCheck(doc, false)),
    vscode.workspace.onDidSaveTextDocument((doc) => { runCheck(doc, false); explorer.refresh(); }),
    vscode.workspace.onDidChangeTextDocument((ev) => scheduleLiveCheck(ev.document)),
    vscode.workspace.onDidCloseTextDocument((doc) => diagnostics.delete(doc.uri))
  );

  // ============================================================================
  // 5. COMPILER-ACCURATE INLINE GHOST-TEXT PREDICTIONS (Tab to accept!)
  // ============================================================================
  context.subscriptions.push(
    vscode.languages.registerInlineCompletionItemProvider(["aero", "aero-arc"], {
      provideInlineCompletionItems(document, position) {
        const cfg = vscode.workspace.getConfiguration("aero");
        if (!cfg.get("enableFilenamePredictions", true)) return [];

        const pred = getFilenamePrediction(document);
        const fullText = document.getText().trim();

        // Case A: Empty file -> suggest full filename-tailored AERO v0.5.0 template inline!
        if (fullText.length === 0 && pred) {
          return [
            new vscode.InlineCompletionItem(
              pred.code,
              new vscode.Range(position, position)
            )
          ];
        }

        // Case B: Context-aware 100% compiler-valid AERO v0.5.0 line/block prediction!
        if (document.languageId === "aero") {
          const smart = computeSmartInlinePrediction(document, position, STD_MEMBERS, pred);
          if (smart && smart.text) {
            const endPos = new vscode.Position(
              position.line,
              position.character + (smart.replaceLen || 0)
            );
            return [
              new vscode.InlineCompletionItem(
                smart.text,
                new vscode.Range(position, endPos)
              )
            ];
          }
        }

        return [];
      }
    })
  );

  // ============================================================================
  // 6. AUTOCOMPLETE (Filename Predictions on Top + 20 Stdlib Namespaces + ARC)
  // ============================================================================
  context.subscriptions.push(
    vscode.languages.registerCompletionItemProvider(
      "aero",
      {
        provideCompletionItems(document, position) {
          const linePrefix = document.lineAt(position).text.slice(0, position.character);
          const nsMatch = linePrefix.match(/([a-zA-Z_][a-zA-Z0-9_]*)\.$/);
          if (nsMatch && STD_MEMBERS[nsMatch[1]]) {
            return STD_MEMBERS[nsMatch[1]].map((sig) => {
              const name = sig.split("(")[0];
              const item = new vscode.CompletionItem(name, vscode.CompletionItemKind.Method);
              item.detail = `${nsMatch[1]}.${sig}`;
              return item;
            });
          }

          const items = [];
          const cfg = vscode.workspace.getConfiguration("aero");
          if (cfg.get("enableFilenamePredictions", true)) {
            const pred = getFilenamePrediction(document);
            if (pred) {
              // Full filename-predicted template at very top
              const tpl = new vscode.CompletionItem(
                `★ ${pred.label}`,
                vscode.CompletionItemKind.Snippet
              );
              tpl.sortText = "00_pred_full";
              tpl.detail = `Dosya Adı Tahmini — ${pred.category}`;
              tpl.documentation = new vscode.MarkdownString(`${pred.detail}\n\n\`\`\`aero\n${pred.code}\`\`\``);
              tpl.insertText = pred.code;
              tpl.filterText = `${pred.label} main template aero ${path.basename(document.fileName, ".ar")}`;
              items.push(tpl);

              // Recommended `use <ns>` for this filename
              for (let i = 0; i < pred.namespaces.length; i++) {
                const ns = pred.namespaces[i];
                const uItem = new vscode.CompletionItem(`use ${ns}`, vscode.CompletionItemKind.Module);
                uItem.sortText = `01_pred_use_${i}`;
                uItem.detail = `★ '${path.basename(document.fileName)}' için önerilen kütüphane`;
                uItem.insertText = `use ${ns}`;
                items.push(uItem);
              }

              // Recommended filename-specific snippet lines
              for (let i = 0; i < (pred.snippets || []).length; i++) {
                const sn = pred.snippets[i];
                const sItem = new vscode.CompletionItem(sn.label, vscode.CompletionItemKind.Snippet);
                sItem.sortText = `02_pred_sn_${i}`;
                sItem.detail = `★ Tahmin: ${sn.detail}`;
                sItem.insertText = sn.label;
                items.push(sItem);
              }
            }
          }

          for (const kw of AERO_KEYWORDS) items.push(new vscode.CompletionItem(kw, vscode.CompletionItemKind.Keyword));
          for (const ty of AERO_TYPES) items.push(new vscode.CompletionItem(ty, vscode.CompletionItemKind.TypeParameter));
          for (const ns of Object.keys(STD_MEMBERS)) items.push(new vscode.CompletionItem(ns, vscode.CompletionItemKind.Module));
          return items;
        }
      },
      "."
    ),
    vscode.languages.registerCompletionItemProvider("aero-arc", {
      provideCompletionItems(document, position) {
        const line = document.lineAt(position).text.slice(0, position.character);
        if (/file_type\s*=\s*"?$/.test(line)) {
          return ["\"exe\"", "\"dll\"", "\"sys\"", "\"obj\"", "\"iso\""].map((v) => new vscode.CompletionItem(v, vscode.CompletionItemKind.Value));
        }
        if (/mode\s*=\s*"?$/.test(line)) {
          return ["\"console\"", "\"gui\"", "\"library\"", "\"driver\"", "\"kernel\"", "\"object\""].map((v) => new vscode.CompletionItem(v, vscode.CompletionItemKind.Value));
        }
        if (/optimization\s*=\s*"?$/.test(line)) {
          return ["\"release\"", "\"debug\"", "\"size\""].map((v) => new vscode.CompletionItem(v, vscode.CompletionItemKind.Value));
        }
        const items = [];
        const pred = getFilenamePrediction(document);
        if (pred) {
          const tpl = new vscode.CompletionItem(`★ ${pred.label}`, vscode.CompletionItemKind.Snippet);
          tpl.sortText = "00_arc_pred";
          tpl.detail = pred.detail;
          tpl.insertText = pred.code;
          items.push(tpl);
        }
        for (const [k, doc] of Object.entries(ARC_KEYS)) {
          const item = new vscode.CompletionItem(k, vscode.CompletionItemKind.Property);
          item.documentation = doc;
          item.insertText = `${k} = `;
          items.push(item);
        }
        return items;
      }
    })
  );

  // Signature Help
  context.subscriptions.push(
    vscode.languages.registerSignatureHelpProvider(
      "aero",
      {
        provideSignatureHelp(document, position) {
          const line = document.lineAt(position).text.slice(0, position.character);
          const m = line.match(/([a-zA-Z_][a-zA-Z0-9_]*)\.([a-zA-Z_][a-zA-Z0-9_]*)\(([^)]*)$/);
          if (!m) return null;
          const list = STD_MEMBERS[m[1]];
          if (!list) return null;
          const sigText = list.find((s) => s.startsWith(`${m[2]}(`));
          if (!sigText) return null;
          const help = new vscode.SignatureHelp();
          const info = new vscode.SignatureInformation(`${m[1]}.${sigText}`);
          const paramMatch = sigText.match(/\(([^)]*)\)/);
          if (paramMatch && paramMatch[1].trim()) {
            info.parameters = paramMatch[1].split(",").map((p) => new vscode.ParameterInformation(p.trim()));
          }
          help.signatures = [info];
          help.activeSignature = 0;
          help.activeParameter = (m[3].match(/,/g) || []).length;
          return help;
        }
      },
      "(",
      ","
    )
  );

  // Hover Documentation (supports both `namespace.method` and single tokens!)
  context.subscriptions.push(
    vscode.languages.registerHoverProvider(["aero", "aero-arc"], {
      provideHover(document, position) {
        const range = document.getWordRangeAtPosition(position);
        if (!range) return null;
        const word = document.getText(range);
        if (document.languageId === "aero-arc" && ARC_KEYS[word]) {
          return new vscode.Hover(`**ARC Setting \`${word}\`**\n\n${ARC_KEYS[word]}`);
        }
        // Check `namespace.method` hover!
        const lineText = document.lineAt(position.line).text;
        const prefix = lineText.slice(0, range.start.character);
        const dotMatch = prefix.match(/([a-zA-Z_][a-zA-Z0-9_]*)\.$/);
        if (dotMatch && STD_MEMBERS[dotMatch[1]]) {
          const ns = dotMatch[1];
          const hit = STD_MEMBERS[ns].find((s) => s.startsWith(`${word}(`));
          if (hit) {
            return new vscode.Hover(new vscode.MarkdownString(`**AERO v0.5.0 Stdlib**\n\`\`\`aero\n${ns}.${hit}\n\`\`\``));
          }
        }
        if (STD_MEMBERS[word]) {
          const preview = STD_MEMBERS[word].slice(0, 12).join("`, `");
          return new vscode.Hover(new vscode.MarkdownString(`**AERO Stdlib \`${word}\`** (${STD_MEMBERS[word].length} fonksiyon)\n\n\`${preview}\``));
        }
        if (AERO_TYPES.includes(word)) {
          return new vscode.Hover(`**AERO Static Type \`${word}\`** — compile-time verified native type.`);
        }
        return null;
      }
    })
  );

  // Formatter, Symbols, Definition, References, Rename, Semantic Tokens
  context.subscriptions.push(
    vscode.languages.registerDocumentFormattingEditProvider("aero", {
      provideDocumentFormattingEdits(document) {
        const fullRange = new vscode.Range(0, 0, document.lineCount, 0);
        return [vscode.TextEdit.replace(fullRange, formatAeroSource(document.getText()))];
      }
    }),
    vscode.languages.registerDocumentSymbolProvider("aero", {
      provideDocumentSymbols(document) {
        const symbols = [];
        for (let i = 0; i < document.lineCount; i++) {
          const text = document.lineAt(i).text;
          const m = text.match(/^\s*(?:export\s+|kernel\s+)?(function|fn|struct|enum|module)\s+([a-zA-Z_][a-zA-Z0-9_]*)/);
          if (m) {
            const kind = (m[1] === "function" || m[1] === "fn") ? vscode.SymbolKind.Function : m[1] === "struct" ? vscode.SymbolKind.Struct : m[1] === "enum" ? vscode.SymbolKind.Enum : vscode.SymbolKind.Module;
            const range = document.lineAt(i).range;
            symbols.push(new vscode.DocumentSymbol(m[2], m[1], kind, range, range));
          }
        }
        return symbols;
      }
    }),
    vscode.languages.registerDefinitionProvider("aero", {
      provideDefinition(document, position) {
        const range = document.getWordRangeAtPosition(position);
        if (!range) return null;
        const word = document.getText(range);
        const esc = word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        const re = new RegExp(`\\b(?:function|fn|struct|enum|set|const|module)\\s+${esc}\\b`);
        for (let i = 0; i < document.lineCount; i++) {
          if (re.test(document.lineAt(i).text)) {
            return new vscode.Location(document.uri, new vscode.Position(i, 0));
          }
        }
        return null;
      }
    }),
    vscode.languages.registerReferenceProvider("aero", {
      provideReferences(document, position) {
        const range = document.getWordRangeAtPosition(position);
        if (!range) return [];
        const word = document.getText(range);
        const esc = word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        const locs = [];
        const re = new RegExp(`\\b${esc}\\b`, "g");
        for (let i = 0; i < document.lineCount; i++) {
          const line = stripStringsAndCommentsKeepOffsets(document.lineAt(i).text);
          let m;
          while ((m = re.exec(line)) !== null) {
            locs.push(new vscode.Location(document.uri, new vscode.Range(i, m.index, i, m.index + word.length)));
          }
        }
        return locs;
      }
    }),
    vscode.languages.registerRenameProvider("aero", {
      provideRenameEdits(document, position, newName) {
        const range = document.getWordRangeAtPosition(position);
        if (!range) return null;
        const word = document.getText(range);
        const esc = word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        const edit = new vscode.WorkspaceEdit();
        const re = new RegExp(`\\b${esc}\\b`, "g");
        for (let i = 0; i < document.lineCount; i++) {
          const line = stripStringsAndCommentsKeepOffsets(document.lineAt(i).text);
          let m;
          while ((m = re.exec(line)) !== null) {
            edit.replace(document.uri, new vscode.Range(i, m.index, i, m.index + word.length), newName);
          }
        }
        return edit;
      }
    }),
    vscode.languages.registerDocumentSemanticTokensProvider(
      "aero",
      {
        provideDocumentSemanticTokens(document) {
          const builder = new vscode.SemanticTokensBuilder(SEMANTIC_LEGEND);
          const nsSet = new Set(Object.keys(STD_MEMBERS));
          const tySet = new Set(AERO_TYPES);
          const re = /\b[A-Za-z_][A-Za-z0-9_]*\b/g;
          for (let i = 0; i < document.lineCount; i++) {
            const text = stripStringsAndCommentsKeepOffsets(document.lineAt(i).text);
            let m;
            while ((m = re.exec(text)) !== null) {
              const w = m[0];
              if (nsSet.has(w)) builder.push(i, m.index, w.length, 0, 0);
              else if (tySet.has(w)) builder.push(i, m.index, w.length, 1, 0);
            }
          }
          return builder.build();
        }
      },
      SEMANTIC_LEGEND
    )
  );

  // ============================================================================
  // 7. DEDICATED AERO TERMINAL (Guaranteed PATH + Clean `aero <filename>`!)
  // ============================================================================
  let aeroTerminal = null;
  let aeroTerminalCwd = null;

  context.subscriptions.push(
    vscode.window.onDidCloseTerminal((closed) => {
      if (closed === aeroTerminal) {
        aeroTerminal = null;
        aeroTerminalCwd = null;
      }
    })
  );

  function getOrCreateAeroTerminal(cwd) {
    const dir = getAeroDir();
    const env = {};
    if (dir) {
      env.PATH = `${dir}${path.delimiter}${process.env.PATH || ""}`;
    }
    if (!aeroTerminal || (cwd && aeroTerminalCwd && aeroTerminalCwd.toLowerCase() !== cwd.toLowerCase())) {
      if (aeroTerminal) {
        aeroTerminal.dispose();
      }
      aeroTerminalCwd = cwd || undefined;
      aeroTerminal = vscode.window.createTerminal({
        name: "AERO",
        cwd: aeroTerminalCwd,
        env
      });
    }
    return aeroTerminal;
  }

  context.subscriptions.push(
    vscode.commands.registerCommand("aero.run", async (resourceUri) => {
      let targetPath = resourceUri && resourceUri.fsPath ? resourceUri.fsPath : null;
      const activeEditor = vscode.window.activeTextEditor;

      if (!targetPath && activeEditor) {
        if (activeEditor.document.isDirty) {
          await activeEditor.document.save();
        }
        targetPath = activeEditor.document.fileName;
      }

      if (!targetPath || !targetPath.toLowerCase().endsWith(".ar")) {
        vscode.window.showWarningMessage("Çalıştırmak için bir .ar AERO dosyası açın.");
        return;
      }

      const fileDir = path.dirname(targetPath);
      const fileBase = path.basename(targetPath);
      const term = getOrCreateAeroTerminal(fileDir);
      term.show(true);

      // Safe filename check & quoting to prevent shell command injection
      const safeArg = formatSafeTerminalArg(fileBase);
      if (!safeArg) {
        vscode.window.showErrorMessage("Güvenlik uyarısı: Dosya adı geçersiz kabuk karakterleri içeriyor.");
        return;
      }
      term.sendText(`aero ${safeArg}`, true);
    }),

    vscode.commands.registerCommand("aero.build", async (resourceUri) => {
      let targetPath = resourceUri && resourceUri.fsPath ? resourceUri.fsPath : null;
      const activeEditor = vscode.window.activeTextEditor;

      if (!targetPath && activeEditor) {
        if (activeEditor.document.isDirty) {
          await activeEditor.document.save();
        }
        if (activeEditor.document.fileName.toLowerCase().endsWith(".arc")) {
          targetPath = activeEditor.document.fileName;
        }
      }

      const wsRoot = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
      const cwd = targetPath ? path.dirname(targetPath) : (wsRoot || process.cwd());
      const arg = targetPath ? path.basename(targetPath) : "build.arc";
      const safeArg = formatSafeTerminalArg(arg);
      if (!safeArg) {
        vscode.window.showErrorMessage("Güvenlik uyarısı: ARC dosya adı geçersiz kabuk karakterleri içeriyor.");
        return;
      }
      const term = getOrCreateAeroTerminal(cwd);
      term.show(true);
      term.sendText(`aero ${safeArg}`, true);
    }),

    vscode.commands.registerCommand("aero.check", async () => {
      const doc = vscode.window.activeTextEditor?.document;
      if (doc) {
        if (doc.isDirty) await doc.save();
        runCheck(doc, false);
        vscode.window.showInformationMessage(`AERO check çalıştırıldı: ${path.basename(doc.fileName)}`);
      }
    }),

    vscode.commands.registerCommand("aero.insertPrediction", async () => {
      const editor = vscode.window.activeTextEditor;
      if (!editor || !["aero", "aero-arc"].includes(editor.document.languageId)) {
        vscode.window.showWarningMessage("Kod tahmini için bir .ar veya .arc dosyası açın.");
        return;
      }
      const pred = getFilenamePrediction(editor.document);
      if (!pred) return;
      await editor.edit((eb) => {
        if (editor.document.getText().trim().length === 0) {
          eb.insert(new vscode.Position(0, 0), pred.code);
        } else {
          eb.insert(editor.selection.active, pred.code);
        }
      });
      vscode.window.setStatusBarMessage(`AERO Tahmin eklendi: ${pred.label}`, 3000);
    }),

    vscode.commands.registerCommand("aero.clean", () => {
      const wsRoot = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath || process.cwd();
      const term = getOrCreateAeroTerminal(wsRoot);
      term.show(true);
      term.sendText("aero clean", true);
    }),

    vscode.commands.registerCommand("aero.newProject", async () => {
      const root = vscode.workspace.workspaceFolders?.[0];
      if (!root) {
        vscode.window.showErrorMessage("Önce bir klasör (workspace) açın.");
        return;
      }
      const srcDir = path.join(root.uri.fsPath, "src");
      fs.mkdirSync(srcDir, { recursive: true });
      const mainFile = path.join(srcDir, "main.ar");
      const arcFile = path.join(root.uri.fsPath, "build.arc");
      if (!fs.existsSync(mainFile)) {
        fs.writeFileSync(mainFile, "function main():\n    print(\"Hello from AERO!\")\n", "utf8");
      }
      if (!fs.existsSync(arcFile)) {
        fs.writeFileSync(
          arcFile,
          "source = \"src/main.ar\"\noutput = \"build/App.exe\"\nfile_type = \"exe\"\nmode = \"console\"\noptimization = \"release\"\ntarget = \"x86_64-pc-windows-msvc\"\n",
          "utf8"
        );
      }
      explorer.refresh();
      vscode.window.showInformationMessage("AERO projesi oluşturuldu (src/main.ar + build.arc).");
    })
  );
}

function stripStringsAndCommentsKeepOffsets(line) {
  let out = "";
  let inStr = false;
  let escaped = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (inStr) {
      out += " ";
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === "\"") {
        inStr = false;
      }
    } else if (ch === "/" && line[i + 1] === "/") {
      out += " ".repeat(line.length - i);
      break;
    } else if (ch === "\"") {
      inStr = true;
      out += " ";
    } else {
      out += ch;
    }
  }
  return out;
}

function formatSafeTerminalArg(fileName) {
  if (!fileName || /[;&|`$<>()\r\n\0"']/.test(fileName)) {
    return null;
  }
  return /\s/.test(fileName) ? `"${fileName}"` : fileName;
}

function deactivate() {}

module.exports = { activate, deactivate };
