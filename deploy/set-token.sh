#!/bin/sh
# Lee el token de Discord por stdin y lo guarda en /etc/uade-profes-bot.env.
set -e
T=$(head -c 200 | tr -d "\r\n\t ")
case "$T" in *[!A-Za-z0-9._-]*|"") echo "token invalido"; exit 1;; esac
sed -i "s|^DISCORD_TOKEN=.*|DISCORD_TOKEN=$T|" /etc/uade-profes-bot.env
echo "token guardado (${#T} caracteres)"
