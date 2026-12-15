export type Mode = "MicOnly" | "VideoOnly" | "Both";
export interface Config {
  schema: number;
  serial: string;
  wifi: Record<string, string>;
  source: string;
  output: string;
  gain: number;
  noise_gate_db: number;
  muted: boolean;
  camera_id: string;
  capture_size: string;
  fps: number;
  codec: string;
  bitrate: number;
  rotation: number;
  mirror: boolean;
  zoom: number;
}
export interface Device {
  serial: string;
  model: string;
  android: string;
  battery: number | null;
  temp: number | null;
  status: string;
}
export interface Snapshot {
  revision: number;
  phase: string;
  mode: Mode | null;
  session_id: string;
  video_state: string;
  audio_state: string;
  muted: boolean;
  error_message: string;
  error_code: string;
  video_stats: {
    codec: string;
    size: [number, number];
    backend: string;
    received_fps: number;
    decoded_fps: number;
    output_fps: number;
    age_ms: number;
    repeats: number;
    black: number;
    drops: number;
  } | null;
}
export interface Check {
  name: string;
  status: "ok" | "missing" | "warn" | "info";
  detail: string;
}
export interface Level {
  rms_db: number;
  peak: number;
  buffer_ms: number;
  underruns: number;
  gated: boolean;
}
export interface Log {
  ts: number;
  message: string;
}
