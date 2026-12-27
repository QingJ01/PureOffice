# 百万字文稿：在正文里连续输入 100 次，退格 100 次，再滚动 100 次
# 用 FDL_OPEN 指定要打开的文稿，完整命令见 docs/PERFORMANCE.md
resize 1280 800
wait 2500
click 640 420
wait 300
bench 100 type x
shot typed
bench 100 key backspace
bench 100 wheel 640 500 40
shot bench-end
