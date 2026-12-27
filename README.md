# Telegram Price Tracker Bot

A lightweight, self-hosted price-tracking bot designed specifically for resource-constrained edge devices (such as smartphones running **PostmarketOS**). It runs inside a single, isolated Docker container and uses Telegram long-polling to communicate securely without exposing open ports to the public internet.

## 🚀 Features

- **Single Container Architecture**: Combines the Telegram Bot interface and a background worker into a single, low-resource Python process.
- **No Open Ports Required**: Uses Telegram's `getUpdates` (Long Polling) method, eliminating the need for public webhook URLs, SSL certificates, or port forwarding.
- **Multi-Store Support**: Custom lightweight scrapers designed for **Amazon** and **PC Componentes**.
- **Persistent Storage**: Utilizes an embedded **SQLite** database stored in a Docker volume, avoiding heavy database engines.
- **Optimized for ARM/Edge Devices**: Built on Python 3 slim with native parsing (`BeautifulSoup` + `lxml`) to minimize CPU and RAM overhead.

---

## 📁 Folder Structure

```text
price-bot-unified/
├── Dockerfile              # Optimized multi-stage or slim build for ARM/x86
├── requirements.txt        # Python dependencies (telegram bot, scraper, scheduler)
├── .env.example            # Environment variables template
└── src/
    ├── main.py             # Main entry point (Telegram bot handlers + APScheduler)
    ├── scraper.py          # HTTP requests and HTML parsing logic (Amazon, PC Componentes)
    └── database.py         # SQLite connection and query manager
```

---

## ⚙️ Configuration (`.env.example`)

Create a `.env` file in the root directory based on the following template before building your container:

```env
# Telegram Bot Configuration
TELEGRAM_TOKEN=your_telegram_bot_token_here

# Monitoring Interval (in hours)
CHECK_INTERVAL_HOURS=4

# Optional: Logging level (INFO, DEBUG)
LOG_LEVEL=INFO
```

---

## 🛠️ Quick Start & Deployment

1. **Clone or create the project directory** on your PostmarketOS device.
2. **Create your `.env` file**:
   ```bash
   cp .env.example .env
   nano .env
   # Add your Telegram Bot Token from @BotFather
   ```
3. **Build and run the Docker container**:
   ```bash
   docker build -t price-tracker-bot .
   docker run -d \
     --name price_bot \
     --restart unless-stopped \
     -v tracker_data:/app/data \
     --env-file .env \
     price-tracker-bot
   ```

---

## 💡 Engineering Highlights for Porfolio

- **Anti-Blocking Strategy**: Uses customized HTTP headers (`User-Agent`, `Accept-Language`) to mimic real desktop and mobile browsers, bypassing basic bot-detection layers.
- **Resource Efficiency**: Bypasses heavy headless browsers (like Selenium or Playwright) which would exhaust the RAM of a smartphone-based server, relying instead on fast DOM traversal.
- **Asynchronous Task Scheduling**: Integrates background monitoring loops cleanly alongside the non-blocking Telegram event loop.
