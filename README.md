## Target host
```
 cargo run -q -p bmw-enet-cli -- --verbose routing --host 172.25.224.1:6801
 ```

## Usage
```
cargo run -p bmw-enet-cli -- --verbose routing --proto bmw --host 172.25.224.1:6801
cargo run -p bmw-enet-cli -- live     --proto bmw --host 172.25.224.1:6801
cargo run -p bmw-enet-cli -- read-dtc --proto bmw --host 172.25.224.1:6801 --target 0x12
```
