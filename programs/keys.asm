.bits 8
.ram 8K
.raw
; Real-time input: move the @ with w a s d, q quits. Shows .raw (keys arrive
; at once), pollc (no waiting), sleep and ANSI cursor control.
    mov  a0, #setup
    bl   puts
    mov  r1, #10            ; column
    mov  r2, #5             ; row
draw:
    mov  r3, #'@'
    bl   plot
frame:
    sleep #20
    pollc a1
    blo  frame              ; no key
    cmp  a1, #'q'
    beq  quit
    mov  r3, #' '
    bl   plot
    cmp  a1, #'w'
    bne  not_w
    cmp  r2, #2
    bls  draw
    sub  r2, r2, #1
not_w:
    cmp  a1, #'s'
    bne  not_s
    cmp  r2, #20
    bhs  draw
    add  r2, r2, #1
not_s:
    cmp  a1, #'a'
    bne  not_a
    cmp  r1, #1
    bls  draw
    sub  r1, r1, #1
not_a:
    cmp  a1, #'d'
    bne  draw
    cmp  r1, #70
    bhs  draw
    add  r1, r1, #1
    b    draw
quit:
    mov  a0, #restore
    bl   puts
    hlt

; put character r3 at row r2, column r1
plot:
    push {lr}
    putc #27
    putc #'['
    mov  r0, r2
    bl   decimal
    putc #';'
    mov  r0, r1
    bl   decimal
    putc #'H'
    putc r3
    pop  {pc}

; print r0 (0-99) as text
decimal:
    mov  r4, #0
tens:
    cmp  r0, #10
    blo  ones
    sub  r0, r0, #10
    add  r4, r4, #1
    b    tens
ones:
    cbz  r4, units
    add  r4, r4, #'0'
    putc r4
units:
    add  r0, r0, #'0'
    putc r0
    ret

puts:
    ldr  a5, [a0]
    cbz  a5, puts_done
    putc a5
    add  a0, a0, #1
    b    puts
puts_done:
    ret

.data
setup:   .asciz "\e[2J\e[?25l\e[1;1Hw a s d to move, q to quit"
restore: .asciz "\e[?25h\e[22;1H"