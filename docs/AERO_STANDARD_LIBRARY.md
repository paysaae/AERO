# AERO Standard Library Reference (`v0.4.0`)

All **26 standard library namespaces** (22 native runtime namespaces in `aero_runtime.lib` + **4 zero-dependency freestanding bare-metal OS namespaces** emitted inline in LLVM IR) have static compile-time type checking in `aero_semantic`.

---

## 1. `math`
- `math.sqrt(x)`, `sin(x)`, `cos(x)`, `tan(x)`, `abs(x)`, `floor(x)`, `ceil(x)`, `round(x)`, `pow(a, b)`, `min(a, b)`, `max(a, b)`, `log(x)`, `exp(x)`, `clamp(x, lo, hi)`, `lerp(a, b, t)`, `sign(x)`, `pi()`, `e()` (`-> float64`)
- `math.abs_int(x)`, `min_int(a, b)`, `max_int(a, b)`, `pow_int(base, exp)`, `gcd(a, b)`, `lcm(a, b)` (`-> int64`)

## 2. `time`
- `time.now_ms() -> int64`, `time.now_sec() -> int64`, `time.perf_ns() -> int64`
- `time.sleep_ms(ms: int64) -> void`

## 3. `random`
- `random.seed(s: int64) -> void`
- `random.int() -> int64`, `random.range(min: int64, max: int64) -> int64`, `random.float() -> float64`

## 4. `string`
- `string.len(s) -> int64`, `index_of(s, needle) -> int64`, `to_int(s) -> int64`, `to_float(s) -> float64`
- `string.concat(a, b)`, `replace(s, from, to)`, `split_left(s, sep)`, `split_right(s, sep)`, `pop_char(s)`, `repeat(s, n)`, `reverse(s)`, `substring(s, start, len)`, `char_at(s, idx)`
- `string.equals(a, b)`, `contains(hay, needle)`, `starts_with(s, prefix)`, `ends_with(s, suffix)` (`-> bool`)
- `string.from_int(v)`, `from_float(v)`, `upper(s)`, `lower(s)`, `trim(s)`

## 5. `filesystem`
- `filesystem.exists(path) -> bool`, `read_text(path) -> string`, `write_text(path, content) -> bool`, `append_text(path, content) -> bool`
- `filesystem.create_file(path) -> bool`, `delete_file(path) -> bool`, `create_dir(path) -> bool`, `copy_file(src, dst) -> bool`
- `filesystem.list_dir(path) -> string`, `file_size(path) -> int64`

## 6. `system`
- `system.os_name() -> string`, `arch() -> string`, `cwd() -> string`, `env_get(name) -> string`, `platform_info() -> string`
- `system.read_line(prompt) -> string` (native UTF-8 Turkish console input), `exec(cmd) -> string`, `args() -> string`
- `system.cpu_count() -> int64`, `exit(code: int32) -> void`

## 7. `memory` & 8. `process` (Safe Process API)
- `memory.get(name: string) -> bool`, `memory.pid() -> int64`, `memory.is_running() -> bool`
- `memory.status() -> string`, `memory.info() -> string`
- `process.exists(name: string) -> bool`, `process.current_pid() -> int64`, `process.list() -> string`
- `process.start(program: string, args: string) -> int64` (returns child PID or `-1`)

## 9. `ui` (DPI-Aware Native Win32 GUI)
- `ui.window(title: string) { ... }`, `ui.size(w: int32, h: int32)`, `ui.background(hex: string)`
- `ui.menu(label: string)`, `ui.row()`, `ui.column()`
- `ui.text(label: string) -> int64`, `ui.button(label: string) { ... }`, `ui.input(placeholder: string) -> int64`
- `ui.checkbox(label: string) -> int64`, `ui.slider(min: int32, max: int32, init: int32) -> int64`
- `ui.progress(percent: int32) -> int64`, `ui.dropdown(csv_items: string) -> int64`
- `ui.panel(title: string, w: int32, h: int32) -> int64`, `ui.tabs(csv_tabs: string) -> int64`
- `ui.image(bmp_path: string, w: int32, h: int32) -> int64`
- Live state APIs: `ui.input_value(id: int64) -> string`, `ui.slider_value(id: int64) -> int64`, `ui.checkbox_value(id: int64) -> bool`, `ui.set_text(id: int64, text: string)`, `ui.set_progress(id: int64, percent: int32)`

## 10. `collections` (Native Data Structures)
- **HashMap**: `collections.map_new() -> int64`, `map_set(id, k, v)`, `map_get(id, k) -> string`, `map_has(id, k) -> bool`, `map_remove(id, k) -> bool`, `map_len(id) -> int64`, `map_free(id)`
- **HashSet**: `collections.set_new() -> int64`, `set_add(id, v)`, `set_has(id, v) -> bool`, `set_remove(id, v) -> bool`, `set_len(id) -> int64`
- **Queue (FIFO)**: `collections.queue_new() -> int64`, `queue_push(id, val)`, `queue_pop(id) -> int64`, `queue_len(id) -> int64`
- **Stack (LIFO)**: `collections.stack_new() -> int64`, `stack_push(id, val)`, `stack_pop(id) -> int64`, `stack_len(id) -> int64`
- **LinkedList**: `collections.list_new() -> int64`, `list_push_back(id, val)`, `list_push_front(id, val)`, `list_pop_front(id) -> int64`, `list_len(id) -> int64`
- **BinaryHeap (Max-Heap)**: `collections.heap_new() -> int64`, `heap_push(id, val)`, `heap_pop(id) -> int64`, `heap_len(id) -> int64`

## 11. `json`
- `json.parse_valid(text: string) -> bool`
- `json.get_string(text: string, key: string) -> string`, `json.get_int(text: string, key: string) -> int64`, `json.get_bool(text: string, key: string) -> bool`
- `json.object_new() -> int64`, `json.object_set_str(id, key, val)`, `json.object_set_int(id, key, val)`, `json.object_to_string(id) -> string`, `json.object_free(id)`

## 12. `thread` (OS Multithreading & Lock-Free Atomics)
- `thread.spawn(worker_fn: function() -> void) -> int64`, `thread.join(handle: int64)`, `thread.current_id() -> int64`, `thread.sleep_ms(ms: int64)`
- `thread.atomic_new(initial: int64) -> int64`, `thread.atomic_add(id: int64, delta: int64) -> int64`, `thread.atomic_load(id: int64) -> int64`, `thread.atomic_store(id: int64, val: int64)`

## 13. `network` (Native TCP Sockets & HTTP/1.1)
- `network.tcp_listen(addr: string) -> int64`, `network.tcp_accept(listener_id: int64) -> int64`
- `network.tcp_connect(addr: string) -> int64`, `network.tcp_send(sock_id: int64, data: string) -> int64`
- `network.tcp_recv(sock_id: int64, max_bytes: int64) -> string`, `network.tcp_close(handle_id: int64)`
- `network.http_get(url: string) -> string`, `network.http_post(url: string, body: string) -> string`

## 14. `database` (Embedded Persistent Key-Value Disk Store)
- `database.open(path: string) -> int64`, `database.put(id, key, val) -> bool`, `database.get(id, key) -> string`
- `database.has(id, key) -> bool`, `database.delete(id, key) -> bool`, `database.count(id) -> int64`
- `database.save(id) -> bool`, `database.close(id)` (flushes to disk)

## 15. `graphics` (Live Win32 Screen Drawing + 2D Canvas & 24-bit BMP Exporter)
- Live Screen Window: `graphics.window(title: string, w: int32, h: int32) -> int64`, `graphics.is_open(win) -> bool`, `graphics.present(win)`, `graphics.close(win)`
- Window Input: `graphics.mouse_x(win) -> int32`, `graphics.mouse_y(win) -> int32`, `graphics.mouse_down(win) -> bool`, `graphics.poll_chars(win) -> string`
- Offscreen & Drawing: `graphics.canvas_new(w: int32, h: int32) -> int64`, `graphics.clear(id, hex)`, `graphics.clear_rgb(id, r, g, b)`
- Pixels & Shapes: `graphics.set_pixel(id, x, y, hex)`, `graphics.set_pixel_rgb(id, x, y, r, g, b)`, `graphics.fill_rect(id, x, y, w, h, hex)`, `graphics.draw_rect(id, x, y, w, h, hex)`
- Lines, Circles & Text: `graphics.draw_circle(id, cx, cy, r, hex)`, `graphics.draw_line(id, x0, y0, x1, y1, hex)`, `graphics.draw_text(id, x, y, text, hex)`
- Export & Cleanup: `graphics.save_bmp(id, path: string) -> bool`, `graphics.canvas_free(id)`

## 16. `keyboard` & 17. `mouse` (Win32 Input Polling)
- `keyboard.is_key_down(vk: int32) -> bool`
- `mouse.x() -> int32`, `mouse.y() -> int32`, `mouse.is_left_down() -> bool`, `mouse.is_right_down() -> bool`

## 18. `hardware` (Win32 System Telemetry)
- `hardware.cpu_cores() -> int64`, `hardware.total_ram_mb() -> int64`, `hardware.avail_ram_mb() -> int64`, `hardware.arch() -> string`

## 19. `audio` (PCM WAV Synthesizer & Beep)
- `audio.write_sine_wav(path: string, freq_hz: float64, duration_ms: int32) -> bool` (16-bit 44.1 kHz Mono PCM WAV)
- `audio.beep(freq_hz: int32, duration_ms: int32) -> bool`

## 20. `debug`
- `debug.assert(cond: bool, msg: string) -> void`

## 21. `ai` (Native Machine Learning, Neural Networks, Tensors, Chatbot & Q-Learning)
- **Neural Networks (MLP + Backprop + Adam + Live Brain Visualizer)**: `ai.mlp_new(in, hidden, out) -> int64`, `ai.net_new() -> int64`, `ai.net_add_layer(net, in, out, act: "relu"|"tanh"|"sigmoid"|"linear")`, `ai.mlp_set_lr(net, lr: float64)`, `ai.dataset_new(in, out) -> int64`, `ai.dataset_add(ds, x: float64[], y: float64[])`, `ai.dataset_add2_1(ds, x1, x2, y)`, `ai.dataset_len(ds) -> int64`, `ai.mlp_train(net, ds, epochs) -> float64`, `ai.mlp_step(net, ds) -> float64`, `ai.mlp_predict(net, x: float64[]) -> float64[]`, `ai.mlp_predict2(net, x1, x2) -> float64`, `ai.mlp_predict_class(net, x: float64[]) -> int64`, `ai.mlp_layer_count(net) -> int32`, `ai.mlp_layer_size(net, layer) -> int32`, `ai.mlp_weight(net, layer, from, to) -> float64`, `ai.mlp_activation(net, layer, neuron) -> float64`, `ai.draw_brain(net, win, x, y, w, h)`, `ai.mlp_save(net, path) -> bool`, `ai.mlp_load(path) -> int64`, `ai.mlp_free(net)`, `ai.dataset_free(ds)`
- **Tensors / Matrix Math**: `ai.tensor_new(r, c) -> int64`, `ai.tensor_rand(r, c) -> int64`, `ai.tensor_set(t, r, c, val)`, `ai.tensor_get(t, r, c) -> float64`, `ai.tensor_matmul(a, b) -> int64`, `ai.tensor_add(a, b) -> int64`, `ai.tensor_relu(t) -> int64`, `ai.tensor_softmax(t) -> int64`, `ai.tensor_dot(a, b) -> float64`, `ai.tensor_cosine_sim(a, b) -> float64`, `ai.tensor_free(t)`
- **Offline Chatbot / Intent AI (TF-IDF + N-Grams)**: `ai.bot_new() -> int64`, `ai.bot_learn(bot, intent, example, reply)`, `ai.bot_train(bot)`, `ai.bot_reply(bot, msg) -> string`, `ai.bot_confidence(bot) -> float64`, `ai.bot_intent(bot) -> string`, `ai.bot_save(bot, path) -> bool`, `ai.bot_load(path) -> int64`, `ai.bot_free(bot)`
- **Reinforcement Learning (Q-Learning)**: `ai.qlearn_new(states, actions, lr, gamma) -> int64`, `ai.qlearn_choose(agent, state, epsilon) -> int32`, `ai.qlearn_update(agent, state, action, reward, next_state)`, `ai.qlearn_best(agent, state) -> int32`, `ai.qlearn_free(agent)`
- **Neuroevolution**: `ai.evo_new(pop, in, h1, h2, h3, out) -> int64`, `ai.evo_think(evo, idx, x0, x1, x2, x3) -> float64`, `ai.evo_set_fitness(evo, idx, fit)`, `ai.evo_next_gen(evo, mut_rate: float64, mut_scale: float64) -> int32`, `ai.evo_neuron_count(evo) -> int32`, `ai.evo_synapse_count(evo) -> int64`, `ai.evo_generation(evo) -> int32`, `ai.evo_best_fitness(evo) -> float64`, `ai.evo_draw_brain(evo, idx, win, x, y, w, h)`, `ai.evo_free(evo)`
- **From-Scratch GPT Transformer Language Model (CPU f32, Native BPE + Multi-Head Attention + Backprop + AdamW)**: `ai.gpt_new(d_model, n_heads, n_layers, ctx_len) -> int64`, `ai.gpt_add_pair(gpt, user_text, bot_text)`, `ai.gpt_load_dataset(gpt, path) -> int64`, `ai.gpt_build_vocab(gpt, target_vocab) -> int32`, `ai.gpt_set_lr(gpt, lr)`, `ai.gpt_step(gpt, batch_size) -> float64`, `ai.gpt_train(gpt, steps, batch_size) -> float64`, `ai.gpt_reply(gpt, prompt, max_tokens, temperature) -> string`, `ai.gpt_param_count(gpt) -> int64`, `ai.gpt_vocab_size(gpt) -> int32`, `ai.gpt_corpus_len(gpt) -> int64`, `ai.gpt_epoch(gpt) -> int64`, `ai.gpt_last_loss(gpt) -> float64`, `ai.gpt_save(gpt, path) -> bool`, `ai.gpt_load(path) -> int64`, `ai.gpt_draw_attention(gpt, win, x, y, w, h)`, `ai.gpt_free(gpt)`
- **Local Ollama HTTP/1.1 Dialogue Client (`127.0.0.1:11434` loopback by default)**: `ai.llm_available(host_port: string) -> bool`, `ai.llm_new(model: string, system_prompt: string) -> int64`, `ai.llm_set_host(llm, host_port: string)`, `ai.llm_chat(llm, user_msg: string) -> string`, `ai.llm_clear(llm)`, `ai.llm_free(llm)`

## 22. `crypto` (Native SHA-256, FNV-1a, Base64, Hex, UUID v4)
- `crypto.sha256(text: string) -> string`, `crypto.fnv1a(text: string) -> int64`
- `crypto.base64_encode(text: string) -> string`, `crypto.base64_decode(b64: string) -> string`
- `crypto.hex_encode(text: string) -> string`, `crypto.hex_decode(hex: string) -> string`
- `crypto.uuid_v4() -> string`

## 23. `cpu` (Freestanding Bare-Metal x86_64 CPU & Port I/O)
- `cpu.hlt()`, `cpu.cli()`, `cpu.sti()`, `cpu.nop()`, `cpu.pause()`, `cpu.io_wait()`, `cpu.reboot()`
- `cpu.rdtsc() -> uint64`, `cpu.read_cr0() -> uint64`, `cpu.read_cr2() -> uint64`, `cpu.read_cr3() -> uint64`, `cpu.write_cr3(pml4: uint64)`
- `cpu.out8(port, val)`, `cpu.in8(port) -> uint8`, `cpu.out16(port, val)`, `cpu.in16(port) -> uint16`, `cpu.out32(port, val)`, `cpu.in32(port) -> uint32`

## 24. `vga` (Freestanding Bare-Metal 80×25 VGA `0xB8000`)
- `vga.color(fg, bg) -> uint8`, `vga.clear(color)`, `vga.put_at(x, y, ch, color)`, `vga.print_at(x, y, text, color)`, `vga.cursor(x, y)`

## 25. `serial` (Freestanding COM1 `0x3F8` UART)
- `serial.init()`, `serial.write_byte(b)`, `serial.print(text)`, `serial.println(text)`

## 26. `ps2` (Freestanding PS/2 Keyboard Controller `0x64` / `0x60`)
- `ps2.has_key() -> bool`, `ps2.read_scancode() -> uint8`

## 27–29. `modding`, `memedit`, `pe`
- See [AERO_MODDING_AND_MEMEDIT_SPEC.md](AERO_MODDING_AND_MEMEDIT_SPEC.md) for the full in-process `modding` & `memedit` APIs and static read-only `pe` analyzer (`pe.open`, `section_*`, `import_*`, `export_*`, `summary`, `close`).
