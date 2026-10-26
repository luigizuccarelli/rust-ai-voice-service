# Overview

A simple llm enabled interface that uses the "hosts" mic and sound card for stream audio, used for text-to-speech and speech-to-text inference to a deepgram backend.
This service has a minimal "claw" set of features (outlined below) and calls JEV (typesafe-ai) for routing, action and parameter parsing 

The minimal claw like features are: 
- document store (read,write,query)
- gmail (read only)
- serpapi (search api using google engine)
- gpio (read,write and spi)
- cron (with dedicated execute functions)

## Usage

clone this repo

```
git clone https://github.com/lmzuccarelli/rust-ai-voice-service

cd rust-ai-voice-service
```

### Build binary

This assumes you have installed Rust


```
make build
```
