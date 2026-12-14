const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { test } = require('node:test');
const vm = require('node:vm');

const source = path => readFileSync(join(__dirname, '..', path), 'utf8');

for (const version of [4, 5]) {
    test(`miditr${version} playback script parses`, () => {
        new vm.Script(source(`miditr/miditr${version}.html`).split('<script>')[1].split('</script>')[0]);
    });
}

test('rows stay on every sixth clock across jitter, tempo changes and restarts', () => {
    let now = 37000;
    let bpm = 120;
    const clocks = [];
    const rows = [];
    const timers = new Set();
    const Scheduler = vm.runInNewContext(source('midi-scheduler.js') + '\nMidiScheduler', {
        performance: { now: () => now },
        setInterval() {},
        clearInterval() {},
        setTimeout(fn) { timers.add(fn); return fn; },
        clearTimeout(fn) { timers.delete(fn); }
    });
    const scheduler = new Scheduler(() => bpm, time => rows.push(time), time => clocks.push(time));
    scheduler.start(now + 10);
    assert.equal(rows[0], 37010);
    for (let i = 0; i < 80; i++) {
        now += [15, 75, 12, 27][i % 4];
        if (i === 40) bpm = 200;
        assert.ok(scheduler.nextMs >= now);
        scheduler.fill();
    }
    assert.ok(Math.abs(clocks[24] - clocks[0] - 500) < 1e-6);
    assert.ok(Math.abs(clocks.at(-1) - clocks.at(-25) - 300) < 1e-6);
    assert.deepEqual(rows, clocks.filter((_, i) => i % 6 === 0));
    const count = clocks.length;
    now += 60000;
    scheduler.fill();
    assert.equal(clocks[count], now);
    assert.equal(clocks.length - count, 9);
    scheduler.stop();
    assert.equal(timers.size, 0);
    now += 1000;
    scheduler.fill();
    assert.equal(clocks.length - count, 9);
    scheduler.start(now);
    assert.equal(rows.at(-2), now);
    scheduler.stop();
});
