# pablock

Projelerinin `.env` dosyaları için yerel, şifreli bir kasa (vault). Native masaüstü uygulaması + CLI; webview yok.

## Sorun

`.env` dosyaları git'e girmez. Bir repoyu silip yeniden klonladığında ya da başka bir klasöre taşıdığında
API anahtarları, veritabanı URL'leri ve diğer gizli değerler de onunla birlikte kaybolur.

pablock her projenin `.env*` dosyalarını tek bir şifreli dosyada tutar. Repoyu silmeden önce `pablock save`,
yeniden klonladıktan sonra `pablock restore` — dosyalar yerine döner. Proje, git remote'u
(`github.com/acme/web` gibi, https/ssh fark etmez) ya da daha önce kullanılan klasör yoluyla otomatik eşleşir.

## Kurulum

Gereken: Rust (stable) ve Linux'ta Wayland/X11 + OpenGL kütüphaneleri.

```sh
./packaging/install.sh
```

Betik `cargo build --release` çalıştırır; binary'yi `~/.local/bin`'e, `.desktop` dosyasını
`~/.local/share/applications`'a, ikonu `~/.local/share/icons/hicolor/scalable/apps`'e kopyalar.
Sadece binary için: `cargo install --path .`

## CLI

```sh
pablock init                      # kasayı oluştur (şifre iki kez, en az 8 karakter)

# repoyu silmeden önce
cd ~/code/web
pablock status                    # ● senkron  ~ değişmiş  ↓ yerelde yok  + kasada yok
pablock save                      # .env, .env.local, apps/api/.env ... kasaya

# yeniden klonladıktan sonra
git clone git@github.com:acme/web.git && cd web
pablock restore                   # dosyaları geri yazar; farklı olanları atlar
pablock restore -f                # farklı olanların üzerine yazar
pablock clone web                 # silinen repoyu eski yerine klonlar, env'leri yazar

pablock list                      # projeler tablosu
pablock show web                  # proje detayı;  pablock show web .env → içerik
pablock edit web .env             # $VISUAL/$EDITOR ile düzenle (geçici dosya /dev/shm'de, 0600, sonra silinir)
pablock set web .env.ci < ci.env  # stdin'den (veya --from DOSYA)
pablock history web .env          # eski sürümler (dosya başına 20)
pablock history web .env --restore 2
pablock run -- npm run dev        # değişkenleri diske yazmadan komuta enjekte et (.env, sonra .env.local)
pablock run -p web --file .env.production -- ./deploy.sh
pablock rename web web-app
pablock rm web .env.local         # -y ile onay sormaz
pablock passwd                    # şifre değiştir
pablock where                     # kasa dosyasının yolu
```

Taranan dosyalar: `.env`, `.env.*`, `*.env` (en fazla 4 klasör derinlik, ≤ 1 MiB, UTF-8).
`.env.example`, `.sample`, `.template`, `.dist`, `.defaults` gibi şablonlar ve `node_modules`, `target`,
`dist`, `.venv` vb. klasörler atlanır. Belirli dosyalar için: `pablock save --only .env.example`.

## Masaüstü uygulaması

`pablock ui` (veya uygulama menüsünden **pablock**). Kilit ekranı → proje listesi → dosyalar, editör,
maskeli anahtar/değer görünümü, geçmiş. Belirli süre hareketsiz kalınca kilitlenir (varsayılan 10 dk) ve
CLI'dan yapılan değişiklikleri canlı olarak gösterir.

## Güvenlik modeli

- Anahtar türetme **Argon2id** (64 MiB, t=3, p=1, rastgele 16 bayt salt); şifreleme
  **XChaCha20-Poly1305** (her kayıtta yeni 24 bayt nonce). Parametreler dosyada saklanır.
- Her şey **yerel**: ağ bağlantısı, bulut, telemetri yok.
- **Şifreyi unutursan kurtarma yok.** Kasa açılamaz; arka kapı yoktur.
- Kayıtlar atomik yapılır (geçici dosya → fsync → rename) ve önceki sürüm `vault.pablock.bak` olarak
  saklanır. Kasa dosyasını yedeklemek güvenlidir (zaten şifreli); şifre değiştirdikten sonra `.bak`
  bir sonraki kayda kadar eski şifreyle açılır.
- İzinler: klasör 0700, kasa ve geri yazılan `.env` dosyaları 0600. Geri yükleme `..`, mutlak yollar
  ve symlink üzerinden yazmayı reddeder.
- İki pablock süreci aynı anda yazarsa ikincisi çakışma hatası alır; veri sessizce ezilmez.
- Kasa açıkken çözülmüş içerik süreç belleğindedir; anahtar kilitlenince/çıkışta sıfırlanır.

## Kasa konumu

Varsayılan: `~/.local/share/pablock/vault.pablock` (Linux; diğer sistemlerde platformun veri klasörü).

## Ortam değişkenleri

| Değişken | Anlamı |
|---|---|
| `PABLOCK_VAULT` | Kasa dosyasının yolu |
| `PABLOCK_PASSWORD` | Şifreyi sormadan kullan (betikler için; shell geçmişine dikkat). Alternatif: `--password-stdin` |
| `PABLOCK_NEW_PASSWORD` | `pablock passwd` için yeni şifre (etkileşimsiz) |
| `NO_COLOR` | Renkli çıktıyı kapat |
| `VISUAL` / `EDITOR` | `pablock edit` için editör (yoksa `nano`, sonra `vi`) |
| `PABLOCK_KDF_FAST` | **Sadece testler için** — zayıf KDF parametreleri. Gerçek kullanımda ayarlama. |

## Geliştirme

```sh
cargo test
cargo clippy --all-targets

# arayüzün ekran dışı (pencere açmadan) PNG görüntüleri — wgpu/lavapipe ile
PABLOCK_SNAPSHOT_DIR=/tmp/pablock-shots cargo test --bin pablock snapshots -- --ignored
```

Arayüz native egui (webview yok); görsel dil Vercel Geist: token'lar `src/gui/theme.rs`,
bileşenler `src/gui/widgets.rs`, fontlar `assets/fonts` (Geist, OFL lisansı).

Lisans: MIT. Mimari sözleşme: [`docs/CONTRACT.md`](docs/CONTRACT.md).
