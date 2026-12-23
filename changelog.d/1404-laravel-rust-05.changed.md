- **Breaking:** the console logs through the same log as the server. A line
  names the template of a route and no longer the path, and the log goes to
  standard output, as JSON in the image. `LOG_CHANNEL` and the framework's
  other channels are no longer read, and the `OTEL_*` variables no longer
  export traces from the console, whose spans named the path. `LOG_LEVEL`,
  `RUST_LOG` and `LOG_FORMAT` keep their meaning.
- The console runs on laravel-rust 0.5.0.
