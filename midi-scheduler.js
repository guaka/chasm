// Web MIDI timestamps are relative to the document's performance.timeOrigin.
class MidiScheduler {
    constructor(getBpm, playStep, sendClock, showStep) {
        this.getBpm = getBpm;
        this.playStep = playStep;
        this.sendClock = sendClock;
        this.showStep = showStep;
        this.playheads = new Set();
        this.fill = this.fill.bind(this);
    }

    start(startMs) {
        this.nextMs = startMs;
        this.tick = 0;
        this.running = true;
        this.fill();
        // Keep filling during worker startup and when workers are unavailable
        // (e.g. opening the tracker directly from disk).
        this.timer = setInterval(this.fill, 15);
        try {
            this.worker ??= new Worker('../sequencer-worker.js');
            this.worker.onmessage = () => {
                if (!this.running) return;
                clearInterval(this.timer);
                this.fill();
            };
            this.worker.postMessage({ tickMs: 15 });
        } catch {
            // The interval above remains active.
        }
    }

    fill() {
        if (!this.running) return;
        const now = performance.now();
        const interval = 2500 / Math.max(32, Math.min(255, Number(this.getBpm()) || 125));
        // After suspension, resume on the next tick without flooding the port.
        if (this.nextMs < now - interval) this.nextMs = now;
        while (this.nextMs <= now + 100) {
            const time = this.nextMs;
            if (this.tick % 6 === 0) {
                const row = this.playStep(time);
                const timer = setTimeout(() => {
                    this.playheads.delete(timer);
                    this.showStep(row);
                }, Math.max(0, time - performance.now()));
                this.playheads.add(timer);
            }
            this.sendClock(time);
            this.tick++;
            this.nextMs += interval;
        }
    }

    stop() {
        this.running = false;
        clearInterval(this.timer);
        for (const timer of this.playheads) clearTimeout(timer);
        this.playheads.clear();
        this.worker?.postMessage({ tickMs: 0 });
    }
}
