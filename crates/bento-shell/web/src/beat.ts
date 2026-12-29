// In a worker: a browser slows down the timers of a page that no one looks at, past the lease of a session.
setInterval(() => postMessage(0), 20_000);
