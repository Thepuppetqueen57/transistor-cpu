; Stores the first six squares in data memory, then loads and adds them.
; Needs at least 6 bits. Expected output: 55 (0+1+4+9+16+25).
; Memory is addressed through the X register: [x+offset].
    ldx 0               ; X = i
    ldi r2, 0           ; i*i
    ldi r3, 1           ; 2i+1
fill:
    st  [x], r2         ; ram[i] = i*i
    add r2, r3          ; (i+1)^2 = i^2 + 2i + 1
    addi r3, 2
    addx 1
    cmpx 6
    jnz fill

    ldi r4, 0           ; total
    ldx 0
sum:
    ld  r2, [x]
    add r4, r2
    addx 1
    cmpx 6
    jnz sum
    out r4
    hlt
