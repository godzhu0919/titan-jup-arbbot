sudo apt install -y tmux

tmux -V

操作	命令
列出会话	tmux ls
进入会话	tmux a -t 名称
删除会话	tmux kill-session -t 名称
后台创建	tmux new -ds 名称
向会话发命令	tmux send-keys -t 名称 "cmd" Enter

tmux a -t tessv1
tmux kill-session -t tessv1
创建在后台运行
tmux new -s ping -d "ping 8.8.8.8"

cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml

tmux new -s tessv1 -d "cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml"

tmux new -s tessv2 -d "cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml"

tmux new -s tessv3 -d "cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml"

tmux new -s tessv4 -d "cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml"

tmux new -s tessv5 -d "cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml"

tmux new -s tessv6 -d "cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml"

tmux new -s tessv7 -d "cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml"

tmux new -s tessv8 -d "cargo b -r && ./target/release/metis_arbitrage -c ./usdc_swap.toml"


tmux new -s jup -d "cd ~/solana-project/okxArbBot/scripts && ./metis-binary --binary-key 31652c11-9e1c-4ffa-9c84-43aa0df04f39 --rpc-url http://127.0.0.1:8899 --rpc-accounts-sync-gma-concurrency 1000 --host 127.0.0.1 --port 9601"

for i in {1..4}; do
  tmux kill-session -t tl$i 2>/dev/null
  tmux new -ds tl$i "./target/release/metis_arbitrage -c ./usdc_swap.toml"
done

for i in {1..8}; do
  tmux kill-session -t tessv$i
done


 "27G8MtK7VtTcCHkpASjSDdkWWYfoqT6ggEuKidVJidD4",
  "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB",
  "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs",
  "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn",
  "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN",
  "2b1kV6DkPAnxd5ixfnxCpjxmKwqjjaYmCZfHsFu24GXo",
  "9BB6NFEcjBCtnNLFko2FqVQBq8HHM13kCyYcdQbgpump"



"USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB",
  "So11111111111111111111111111111111111111112",
  "zBTCug3er3tLyffELcvDNrKkCymbPWysGcWihESYfLg",
  "2u1tszSeqZ3qBWF3uNGPFc8TzMk2tdiwknnRMWGWjGWH",
  "3NZ9JMVBmGAqocybic2c7LQCJScmgsAZ6vQqTDzcqmJh",
  "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij",
  "CtzPWv73Sn1dMGVU3ZtLv9yWSyUAanBni19YWDaznnkn"


cargo r -r -- \
  --swap-token-a EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v \
  --swap-token-x So11111111111111111111111111111111111111112,USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB,2u1tszSeqZ3qBWF3uNGPFc8TzMk2tdiwknnRMWGWjGWH,3NZ9JMVBmGAqocybic2c7LQCJScmgsAZ6vQqTDzcqmJh,CtzPWv73Sn1dMGVU3ZtLv9yWSyUAanBni19YWDaznnkn,27G8MtK7VtTcCHkpASjSDdkWWYfoqT6ggEuKidVJidD4,Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB,7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs,J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn,JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN,cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij,2b1kV6DkPAnxd5ixfnxCpjxmKwqjjaYmCZfHsFu24GXo,zBTCug3er3tLyffELcvDNrKkCymbPWysGcWihESYfLg \
  --swap-amount-min 0.3 \
  --swap-amount-max 0.5 \
  --swap-instruction-version V2 \
  --swap-restrict-intermediate-tokens true


curl --request GET \
  --url 'http://0.0.0.0:9601/quote?slippageBps=0&swapMode=ExactIn&restrictIntermediateTokens=false&maxAccounts=36&instructionVersion=V1&inputMint=So11111111111111111111111111111111111111112&outputMint=EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v&amount=400000000&onlyDirectRoutes=false' | jq .


curl --request GET \
  --url 'http://0.0.0.0:9601/quote?slippageBps=0&swapMode=ExactIn&restrictIntermediateTokens=false&maxAccounts=64&instructionVersion=V1&inputMint=2u1tszSeqZ3qBWF3uNGPFc8TzMk2tdiwknnRMWGWjGWH&outputMint=EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v&amount=400000000&onlyDirectRoutes=true' | jq .


curl "http://0.0.0.0:9601/quote \
?inputMint=So11111111111111111111111111111111111111112 \
&outputMint=EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v \
&amount=100000000 \
&slippageBps=50 \
&dexes=Scorch"

 curl "http://0.0.0.0:9601/quote?inputMint=EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v&outputMint=So11111111111111111111111111111111111111112&amount=100000000&slippageBps=50&dexes=Scorch"


#redis操作
#连接
redis-cli -a 123456

#获取所有Key
KEYS *

#查看缓存
GET jup:swapix:123

#删除缓存
DEL jup:swapix:123

#清理数据库
FLUSHDB




