import os
import subprocess
import json
import glob

import os

videos_dir = os.path.join(os.path.expanduser("~"), "Videos", "OpenScreenRec")

def run_ffprobe(filepath):
    cmd = [
        "ffprobe", "-v", "error",
        "-show_entries", "format=duration,size,bit_rate:stream=index,codec_type,codec_name,nb_frames,duration,start_time",
        "-of", "json", filepath
    ]
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0:
        return None
    return json.loads(res.stdout)

def count_decoded_samples(filepath):
    cmd = [
        "ffmpeg", "-v", "error",
        "-i", filepath,
        "-vn", "-f", "null",
        "-af", "astats=metadata=1:reset=1",
        "-"
    ]
    # or simpler: decode to raw pcm and count bytes
    cmd_pcm = [
        "ffmpeg", "-v", "error",
        "-i", filepath,
        "-vn", "-f", "s16le",
        "-"
    ]
    proc = subprocess.Popen(cmd_pcm, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    stdout, _ = proc.communicate()
    # s16le stereo is 4 bytes per sample frame
    sample_frames = len(stdout) // 4
    return sample_frames

def analyze_file(filepath):
    data = run_ffprobe(filepath)
    if not data:
        print(f"Failed to probe {filepath}")
        return
    streams = data.get("streams", [])
    fmt = data.get("format", {})
    
    v_stream = next((s for s in streams if s.get("codec_type") == "video"), None)
    a_stream = next((s for s in streams if s.get("codec_type") == "audio"), None)
    
    print("=" * 70)
    print(f"File: {os.path.basename(filepath)}")
    print(f"Format Duration: {fmt.get('duration')}s, Size: {fmt.get('size')} bytes")
    
    v_frames = v_stream.get("nb_frames") if v_stream else "N/A"
    v_dur = v_stream.get("duration") if v_stream else "N/A"
    print(f"Video (H.264): Frames={v_frames}, Stream Dur={v_dur}s")
    
    if a_stream:
        a_frames = a_stream.get("nb_frames")
        a_dur = a_stream.get("duration")
        decoded_samples = count_decoded_samples(filepath)
        decoded_sec = decoded_samples / 48000.0
        print(f"Audio (AAC): Packets={a_frames}, Stream Dur={a_dur}s, Decoded Samples={decoded_samples} ({decoded_sec:.6f}s)")
        if v_dur != "N/A" and a_dur != "N/A":
            v_d = float(v_dur)
            a_d = float(a_dur)
            print(f"A/V Stream Duration Delta (Audio - Video): {(a_d - v_d)*1000.0:.3f} ms")
            print(f"A/V Decoded Delta (Decoded Audio - Video): {(decoded_sec - v_d)*1000.0:.3f} ms")
    else:
        print("Audio: None")

if __name__ == "__main__":
    import sys
    if len(sys.argv) > 1:
        files = sys.argv[1:]
    else:
        pattern = os.path.join(videos_dir, "*.mp4")
        files = sorted(glob.glob(pattern), key=os.path.getmtime)[-10:]
    for f in files:
        analyze_file(f)
