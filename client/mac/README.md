# kalino-agent for macOS

The part of Kalino that sees a Mac's screen and works its mouse and keys, inside Kalino.app with Kalino's window. The
installer and `uv tool install kalino` bring it already built, and `kalino` starts it.

To work on it:

```bash
cd client/mac
swift build -c release      # .build/release/kalino-agent
```

The first `kalino` asks for Screen Recording, Accessibility, Input Monitoring and Microphone.
