#!/usr/bin/env sh

URL='https://api-v2.solscan.io/v2/token/leaderboard?page=1&page_size=20&sort_by=market_cap&sort_order=desc&type=stablecoin'

curl -sS \
  -H 'accept: application/json, text/plain, */*' \
  -H 'accept-language: zh-CN,zh;q=0.9,en;q=0.8' \
  -H 'origin: https://solscan.io' \
  -H 'referer: https://solscan.io/' \
  -H 'user-agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36' \
  -H 'if-none-match: W/"3a8b-cL77vGMMT36ZW55ueMWLoCQx8/Y"' \
  -b '_ga=GA1.1.583643964.1732756343; cf_clearance=ycTABW6oBu46KmEc0ygA9AcYkne.025BF.Cvn9iZ304-1756983694-1.2.1.1-w89Hfhdb1ttrxOG9QYjYZqe1U40htf5Abb78Iy1cOWgaqmZKf6MhyHIB_jv0y6a280OOixvRVSsSTKgUqr1pV3I9isti9Z4j4D2Hq21MOmpZDguqXsSmfTtfse1ZiiBvxpCHQrQ4t2T7dIAHk6W5j3ceuYB94UzE4dBypkJARGXX6gMoytK8vae.kZRJ1wezQ5at8VZnz2wu6fuYcO.hIXdEJLDYW3Si9w8Zz_HGcXQ' \
  "$URL" \
| jq -r '
  . as $r
  | (
      $r.data[]
      | .address as $addr
      | ($r.metadata.tokens[$addr] // {}) as $tok
      | {
          token_address: $addr,
          token_name: ($tok.token_name // null),
          token_symbol: ($tok.token_symbol // null),
          token_decimals: ($tok.token_decimals // null)
        }
      | tojson
    ),
    (
      $r.data
      | map(.address)
      | join(",")
    )
'
