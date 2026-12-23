.bits 8
.ram 8K
; A filter: reads text, writes it with every letter rotated 13 places.
;   echo "Hello" | cargo run --release -- programs/rot13.asm
next:
    getc r0
    blo  done               ; end of input
    orr  r1, r0, #0x20      ; lower-case copy
    sub  r1, r1, #'a'
    cmp  r1, #26
    bhs  write              ; not a letter
    cmp  r1, #13
    blo  forward
    sub  r0, r0, #13
    b    write
forward:
    add  r0, r0, #13
write:
    putc r0
    b    next
done:
    hlt