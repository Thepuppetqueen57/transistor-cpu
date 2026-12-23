.bits 8
.ram 8K
; Guess the number. Shows input, output, subroutines, the stack, and random
; numbers made from how long you take to press Enter.
    mov  a0, #intro
    bl   puts
    mov  r6, #0
seed:                       ; count round 1..100 until a key arrives
    add  r6, r6, #1
    cmp  r6, #100
    bls  poll
    mov  r6, #1
poll:
    pollc a1
    blo  seed               ; C = 0: nothing typed yet
skip:                       ; throw away the rest of that line
    cmp  a1, #'\n'
    beq  ask
    getc a1
    bhs  skip
    b    quit
ask:
    mov  a0, #question
    bl   puts
    bl   read_number        ; answer in r0, C = 0 at end of input
    blo  quit
    cmp  r0, r6
    beq  won
    mov  a0, #low
    blo  say
    mov  a0, #high
say:
    bl   puts
    b    ask
won:
    mov  a0, #yes
    bl   puts
quit:
    hlt

; print the string at a0
puts:
    ldr  a5, [a0]
    cbz  a5, puts_done
    putc a5
    add  a0, a0, #1
    b    puts
puts_done:
    ret

; read a line of digits into r0 (values above 255 wrap)
read_number:
    push {r1, r2, lr}
    mov  r0, #0
digit:
    getc r1
    blo  number_end         ; end of input, C = 0
    cmp  r1, #'\n'
    beq  number_ok
    sub  r1, r1, #'0'
    cmp  r1, #10
    bhs  digit              ; ignore anything else
    lsl  r2, r0, #3         ; r0 = r0*10 + digit
    add  r2, r2, r0
    add  r2, r2, r0
    add  r0, r2, r1
    b    digit
number_ok:
    cmp  r0, r0             ; C = 1
number_end:
    pop  {r1, r2, pc}

.data
intro:    .asciz "I am thinking of a number from 1 to 100. Press Enter to start.\n"
question: .asciz "Your guess? "
low:      .asciz "Too low.\n"
high:     .asciz "Too high.\n"
yes:      .asciz "Correct!\n"