// Wake the page even when animation frames are suspended. Only the page
// computes Web MIDI timestamps, so worker startup and timeOrigin don't matter.
let timer;
self.onmessage = ({ data }) => {
    clearInterval(timer);
    if (data.tickMs) timer = setInterval(() => postMessage('tick'), data.tickMs);
};
