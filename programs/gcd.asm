.bits 8
.ram 8K
; Greatest common divisor of number inputs 0 and 1:  --in 48,18
    in   r1, #0
    in   r2, #1
    cbz  r1, second
    cbz  r2, first
loop:
    cmp  r1, r2
    beq  first
    blo  smaller
    sub  r1, r1, r2
    b    loop
smaller:
    sub  r2, r2, r1
    b    loop
first:
    putn r1
    hlt
second:
    putn r2
    hlt