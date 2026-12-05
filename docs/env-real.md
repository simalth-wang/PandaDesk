# 环境快照字段来源（`env.rs`）

`/api/env` 由 `env::snapshot()` 提供，`env::snapshot_raw()` 返回缩进 2 空格的完整 JSON
（供 `/api/env?raw=1` 使用）。规则：**硬件数值一律来自本机 `/proc`、系统命令或一次真实
出网请求；取不到给诚实兜底字符串/零值，不写死硬件数值。** 属于界面模拟的字段在值上
带「（模拟）」标注或 `serial_simulated: true`，并在 `os_note` 里注明真实宿主。

## 1. 字段表

| 字段 | 类型 | 真实来源命令 / 文件，或模拟标注 |
| --- | --- | --- |
| `hostname` | string | 实测：`/proc/sys/kernel/hostname` |
| `kernel` | string | 实测：`uname -r` |
| `os` | string | 实测：`/etc/os-release` 的 `PRETTY_NAME` |
| `arch` | string | 实测：`uname -m` |
| `cpu_model` | string | 实测：`/proc/cpuinfo` 的 `model name`；兜底 `lscpu -p=ModelName`；再兜底 `Unknown CPU` |
| `cpu_cores` | u32 | 实测：`/proc/cpuinfo` 的 `cpu cores` |
| `cpu_threads` | u32 | 实测：`/proc/cpuinfo` 中 `processor` 条目计数 |
| `cpu_mhz` | f64 | 实测：`/proc/cpuinfo` 的 `cpu MHz` |
| `gpu` | array | 实测：`lspci -nn` 中含 `VGA`/`3D`/`Display` 的行逐条解析为 `{name, vendor}`；兜底 `nvidia-smi -L` |
| `gpu_summary` | string | 有 GPU 时拼接各 `name`；空数组时固定 `软件渲染（llvmpipe）` |
| `gl_renderer` | string | 实测：`glxinfo -B` 的 `OpenGL renderer string:`；兜底 `/proc/driver/nvidia/gpus/*/information`；都没有 → `未知（无 GL 上下文）` |
| `mem_total` | bytes | 实测：`/proc/meminfo` `MemTotal`（kB × 1024） |
| `mem_available` | bytes | 实测：`/proc/meminfo` `MemAvailable`（kB × 1024） |
| `mem_used` | bytes | 派生：`mem_total − mem_available` |
| `mem_total_gb` | f64 | 派生：字节 → GiB，保留 1 位小数 |
| `mem_used_gb` | f64 | 派生：`mem_used` → GiB，保留 1 位小数 |
| `disk_total` | bytes | 实测：`df -k --output=size,used,avail /` 的 size（kB × 1024） |
| `disk_used` | bytes | 实测：同上 used 列 |
| `disk_free` | bytes | 实测：同上 avail 列 |
| `disk_total_gb` | f64 | 派生：字节 → GiB，保留 1 位小数 |
| `disk_used_gb` | f64 | 派生：`disk_used` → GiB，保留 1 位小数 |
| `disk_free_gb` | f64 | 派生：`disk_free` → GiB，保留 1 位小数 |
| `timezone` | string | 实测：`$TZ` → `/etc/timezone` → `/etc/localtime` 链接解析；兜底 `UTC` |
| `ip` | string | 实测出网：`curl -s --max-time 3 https://ip.sb` → 失败再 `https://api.ipify.org` → 再兜底 `ip route get 1.1.1.1` 的 `src`；最后 `127.0.0.1` |
| `uptime_secs` | u64 | 实测：`/proc/uptime` 首字段（秒） |
| `product_model` | string | **模拟标注**：机型代号按 CPU 家族 + 核心数确定性映射，值形如 `MacPro7,1（宿主：AMD EPYC 9Y24 96-Core Processor）`，括号内为真实 `cpu_model` |
| `chip_name` | string | **模拟标注**：界面写作 Apple 芯片；线程数 / 频率来自 `/proc/cpuinfo` 实测。Xeon/EPYC 宿主保留真实型号，形如 `Apple M3 Max（宿主：AMD EPYC 9Y24 96-Core Processor 4 线程 / 2596 MHz）` |
| `serial` | string | **模拟**：`sha256(hostname + /etc/machine-id)[:10]` 大写十六进制，后缀 `（模拟）`，如 `BB3B1EFD89（模拟）` |
| `serial_simulated` | bool | 恒 `true`，标明序列号为派生模拟值 |
| `macos_version` | string | **模拟**：`macOS 15.1 Sequoia`（界面版本，非宿主系统） |
| `os_note` | string | 注明：`界面模拟版本，宿主为 <真实 os>` |
| `host_os` | string | 实测宿主系统，与 `os` 同值 |
| `generated_at` | u64 | 快照生成时刻（Unix 秒） |

> 既有字段名（`hostname, kernel, os, arch, cpu_model, cpu_cores, cpu_threads, cpu_mhz,
> gpu, gpu_summary, mem_total, mem_available, disk_total, disk_free, timezone, ip,
> uptime_secs, product_model, chip_name, serial`）保持不变；其余字段均为追加。

## 2. 机型映射表

`map_model(cpu_model, cores)` 按 CPU 家族关键字优先匹配，未命中家族再按核心数落档。

| CPU 家族 / 关键字（小写匹配） | 映射机型代号 |
| --- | --- |
| Intel Xeon Platinum（含 `xeon` + `platinum`） | `MacBookPro18,3` |
| Intel Xeon Gold（`xeon gold`） | `MacPro7,1` |
| 其他 Intel Xeon | `MacBookPro16,10` |
| AMD EPYC | `MacPro7,1` |
| AMD Ryzen Threadripper | `MacPro7,1` |
| 其他 AMD Ryzen | `MacBookPro18,3` |
| Intel Core i9 | `MacBookPro16,1` |
| Intel Core i7 | `MacBookPro16,10` |
| Intel Core i5 | `MacBookPro15,4` |
| Apple M3 Max | `MacBookPro18,3` |
| Apple M3 Pro | `MacBookPro18,3` |
| Apple M3（其余） | `Mac14,2` |
| Apple M2 Max | `MacBookPro18,3` |
| Apple M2 Pro | `MacBookPro14,5` |
| Apple M2（其余） | `Mac14,2` |
| Apple M1 Max / M1 Pro | `MacBookPro17,1` |
| Apple M1（其余） | `MacBookAir10,1` |
| 未命中家族 · 核心数 0–4 | `MacBookAir10,1` |
| 未命中家族 · 核心数 5–8 | `MacBookPro17,1` |
| 未命中家族 · 核心数 9–14 | `MacBookPro18,3` |
| 未命中家族 · 核心数 ≥15 | `MacPro7,1` |

## 3. `snapshot_raw()` 真实输出示例

下列为在宿主 `Ubuntu 22.04.5 LTS`（内核 `6.6.95.bck.4-rc6-amd64`，AMD EPYC 9Y24
96-Core / 4 线程 / 2596 MHz）上实跑 `snapshot_raw()` 得到的结果；`ip`、`uptime_secs`、
`generated_at`、`serial` 随主机与时刻变化，其余结构与字段名固定。

```json
{
  "arch": "x86_64",
  "chip_name": "Apple M3 Max（宿主：AMD EPYC 9Y24 96-Core Processor 4 线程 / 2596 MHz）",
  "cpu_cores": 1,
  "cpu_mhz": 2596.1,
  "cpu_model": "AMD EPYC 9Y24 96-Core Processor",
  "cpu_threads": 4,
  "disk_free": 8662626304,
  "disk_free_gb": 8.1,
  "disk_total": 10464022528,
  "disk_total_gb": 9.7,
  "disk_used": 1784619008,
  "disk_used_gb": 1.7,
  "generated_at": 1796393345,
  "gl_renderer": "未知（无 GL 上下文）",
  "gpu": [],
  "gpu_summary": "软件渲染（llvmpipe）",
  "host_os": "Ubuntu 22.04.5 LTS",
  "hostname": "vefaas-mslbyq44-u0rfvreg4s-dc9cefo3b2uol2pclnsg-sandbox",
  "ip": "123.57.203.95",
  "kernel": "6.6.95.bck.4-rc6-amd64",
  "macos_version": "macOS 15.1 Sequoia",
  "mem_available": 6790148096,
  "mem_total": 8523505664,
  "mem_total_gb": 7.9,
  "mem_used": 1733357568,
  "mem_used_gb": 1.6,
  "os": "Ubuntu 22.04.5 LTS",
  "os_note": "界面模拟版本，宿主为 Ubuntu 22.04.5 LTS",
  "product_model": "MacPro7,1（宿主：AMD EPYC 9Y24 96-Core Processor）",
  "serial": "BB3B1EFD89（模拟）",
  "serial_simulated": true,
  "timezone": "Asia/Singapore",
  "uptime_secs": 2237
}
```

## 4. 单测

`cargo test -p pandadesk-server env::` 覆盖：

- `model_mapping_xeon_epyc_unknown`：Xeon Platinum → `MacBookPro18,3`；EPYC → `MacPro7,1`；
  未知 CPU 家族按核心数落档命中兜底代号之一。
- `serial_code_deterministic`：同 hostname + machine-id 同输出；hostname 不同则输出不同；
  长度 10、大写十六进制。
- `bytes_to_gb_one_decimal`：字节 → GiB 保留 1 位小数（1 GiB、8323736 kB → 7.9）。
- `parse_lspci_vga_line`：VGA 行解析出名称与厂商 `NVIDIA`；SMBus 行与空行被过滤。
- `sha256_vector_abc`：纯 Rust SHA-256 对照 `abc` / 空串标准摘要向量。
