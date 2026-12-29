#include "motor.h"
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

static uint8_t frames[MOTOR_COUNT][8],urgent[MOTOR_COUNT],ready=1,send_result=MOTOR_SEND_OK;
static uint32_t identifiers[MOTOR_COUNT];
static unsigned cancelled[MOTOR_COUNT];
static uint8_t send_stub(unsigned motor,uint16_t id,const uint8_t data[8],uint8_t immediate)
{
    assert(motor<MOTOR_COUNT);
    memcpy(frames[motor],data,8);
    identifiers[motor]=id; urgent[motor]=immediate;
    return send_result;
}
static uint8_t ready_stub(void) { return ready; }
static void cancel_stub(unsigned motor) { ++cancelled[motor]; }
static void reset(void)
{
    ready=1; send_result=MOTOR_SEND_OK;
    memset(frames,0,sizeof(frames)); memset(cancelled,0,sizeof(cancelled));
    motor_init(send_stub,ready_stub,cancel_stub);
}
static void put_float(uint8_t *out,float value) { uint32_t bits; memcpy(&bits,&value,4); proto_put_u32(out,bits); }
static uint8_t command(uint8_t type,const uint8_t *data,unsigned length,uint32_t now)
{
    proto_packet_t p={0},response={0};
    p.type=type; p.channel=MOTOR_CAN_CHANNEL; p.length=(uint16_t)length;
    if (length) memcpy(p.payload,data,length);
    return motor_command(&p,&response,now);
}
static uint8_t position(uint8_t mask,float gm,float dm,uint32_t now)
{
    uint8_t data[9]={mask}; put_float(data+1,gm); put_float(data+5,dm);
    return command(CMD_MOTOR_POSITION,data,9,now);
}
static void gm_feedback(uint16_t angle,int16_t rpm,uint32_t now)
{
    uint8_t data[8]={(uint8_t)(angle>>8),(uint8_t)angle,(uint8_t)((uint16_t)rpm>>8),(uint8_t)rpm,0,0,30,0};
    motor_receive(MOTOR_CAN_CHANNEL,0x204+MOTOR_GM_ID,0,data,8,now);
}
static void dm_feedback(unsigned state,uint32_t now)
{
    uint8_t data[8]={(uint8_t)((state<<4)|MOTOR_DM_ID),0x7f,0xff,0x7f,0xf7,0xff,31,32};
    motor_receive(MOTOR_CAN_CHANNEL,MOTOR_DM_FEEDBACK_ID,0,data,8,now);
}
static void both_feedback(uint32_t now) { gm_feedback(100,0,now); dm_feedback(1,now); }

static void check_wire_format(void)
{
    uint8_t data[8];
    motor_pack_gm(1,3,data); assert(data[0]==0x40 && data[1]==0);
    for (unsigned i=2;i<8;++i) assert(data[i]==0);
    motor_pack_gm(7,-5,data); assert(data[4]==0xc0 && data[5]==0 && data[0]==0);
    motor_pack_dm(-28,data);
    assert(data[0]==0x7f && data[1]==0xff && data[2]==0x7f && data[3]==0xf0);
    assert(data[4]==0 && data[5]==0 && data[6]==0 && data[7]==0);
    motor_pack_dm(28,data); assert(data[6]==0x0f && data[7]==0xff);
    assert(motor_reserved_id(MOTOR_CAN_CHANNEL,0x1fe));
    assert(motor_reserved_id(MOTOR_CAN_CHANNEL,MOTOR_DM_ID));
    assert(!motor_reserved_id(MOTOR_CAN_CHANNEL%3+1,0x1fe));
    assert(!motor_reserved_id(MOTOR_CAN_CHANNEL,0x123));
}
static void check_feedback_reference(void)
{
    reset(); gm_feedback(8190,-60,1); gm_feedback(2,-60,2);
    assert(fabsf(motor_get(0)->position-4*6.2831853f/8192)<0.00001f);
    assert(fabsf(motor_get(0)->velocity+6.2831853f)<0.00001f);
    assert(motor_get(0)->reference_valid);
    gm_feedback(5,0,103);
    assert(!motor_get(0)->reference_valid);
    assert(position(1,1,0,103)==STATUS_MOTOR_FAULT);
    uint8_t mask=1;
    assert(command(CMD_MOTOR_ZERO,&mask,1,103)==STATUS_OK);
    assert(motor_get(0)->reference_valid && motor_get(0)->position==0);
    dm_feedback(1,103);
    assert(motor_get(1)->driver_state==1 && motor_get(1)->temperature==32);
    assert(fabsf(motor_get(1)->velocity)<0.0025 && fabsf(motor_get(1)->effort)<0.007);
    uint8_t bad[8]={0};
    motor_receive(MOTOR_CAN_CHANNEL%3+1,0x204+MOTOR_GM_ID,0,bad,8,104);
    motor_receive(MOTOR_CAN_CHANNEL,0x204+MOTOR_GM_ID,FLAG_FD,bad,8,104);
    assert(motor_get(0)->feedback_ms==103);
}
static void check_independent_control(void)
{
    reset(); both_feedback(0);
    assert(position(3,1,-1,0)==STATUS_OK);
    motor_poll(1,1);
    assert(motor_get(0)->state==MOTOR_RUNNING && motor_get(1)->state==MOTOR_RUNNING);
    assert(fabsf(motor_get(0)->output-(60.0f*3+30.0f*0.001f)*12/16384)<0.00001f);
    assert(motor_get(1)->output==-10.0f);
    assert(motor_get(1)->integral==0);
    assert(identifiers[0]==(MOTOR_GM_ID<=4 ? 0x1feU:0x2feU) && identifiers[1]==MOTOR_DM_ID);
    assert(!urgent[0] && !urgent[1]);
    assert(position(3,2,NAN,1)==STATUS_INVALID);
    assert(motor_get(0)->target==1 && motor_get(1)->target==-1);
    assert(position(1,2,NAN,1)==STATUS_OK);
    assert(motor_get(1)->target==-1);
    uint8_t mask=1;
    assert(command(CMD_MOTOR_STOP,&mask,1,1)==STATUS_OK);
    motor_poll(2,1);
    assert(motor_get(0)->state==MOTOR_STOPPED && motor_get(1)->state==MOTOR_RUNNING);
    assert(urgent[0] && !urgent[1]);
    for (unsigned i=0;i<8;++i) assert(frames[0][i]==0);
    assert(cancelled[0]>0);
    motor_poll(3,0);
    assert(motor_get(1)->fault==MOTOR_FAULT_HOST && frames[1][7]==0xfd);
    motor_bus_reset(MOTOR_CAN_CHANNEL); assert(motor_get(1)->fault==MOTOR_FAULT_HOST);
    both_feedback(4); motor_poll(4,1);
    assert(motor_get(1)->state==MOTOR_FAULT);
}

static void check_pitch_mit(void)
{
    reset();
    uint8_t feedback[8]={0x11,0x88,0x00,0x7f,0xf7,0xff,30,30};
    assert(!motor_reserved_id(2,0x01) && motor_reserved_id(2,0x02));
    motor_receive(2,0x11,0,feedback,8,1);
    assert(!motor_get(MOTOR_DM)->have_feedback);
    feedback[0]=0x12;
    motor_receive(2,0x12,0,feedback,8,1);
    assert(motor_get(MOTOR_DM)->have_feedback);
    uint8_t tune[25]={2};
    const float values[]={20.0f/3.5f,3.5f,0,10,28,12.5f};
    for (unsigned i=0;i<6;i++) put_float(tune+1+4*i,values[i]);
    assert(command(CMD_MOTOR_TUNE,tune,sizeof(tune),1)==STATUS_OK);
    assert(position(2,0,0.1f,1)==STATUS_OK);
    motor_poll(2,1);
    uint8_t *b=frames[MOTOR_DM];
    assert(identifiers[MOTOR_DM]==0x02);
    int p=(b[0]<<8)|b[1];
    assert(p>=0x8800+261 && p<=0x8800+263);
    assert(((b[2]<<4)|(b[3]>>4))==2047);
    assert((((b[3]&15)<<8)|b[4])==163);
    assert(((b[5]<<4)|(b[6]>>4))==2866);
    assert((((b[6]&15)<<8)|b[7])==2047);
}
static void check_faults_and_arming(void)
{
    reset(); assert(position(1,1,0,0)==STATUS_CLOSED);
    assert(position(2,0,1,0)==STATUS_OK); motor_poll(1,1);
    assert(motor_get(1)->state==MOTOR_STARTING && frames[1][7]==0xfc);
    dm_feedback(1,2); motor_poll(2,1); assert(motor_get(1)->state==MOTOR_RUNNING);
    for (unsigned t=3;t<=103;++t) motor_poll(t,1);
    assert(motor_get(1)->fault==MOTOR_FAULT_FEEDBACK && frames[1][7]==0xfd);
    reset(); both_feedback(0); assert(position(3,1,1,0)==STATUS_OK);
    motor_poll(20,1);
    assert(motor_get(0)->fault==MOTOR_FAULT_TIMING && motor_get(1)->fault==MOTOR_FAULT_TIMING);
    reset(); both_feedback(0); assert(position(3,1,1,0)==STATUS_OK);
    motor_bus_reset(MOTOR_CAN_CHANNEL%3+1); assert(motor_get(0)->state==MOTOR_RUNNING);
    motor_bus_reset(MOTOR_CAN_CHANNEL); assert(motor_get(0)->fault==MOTOR_FAULT_BUS);
    reset(); both_feedback(0); assert(position(2,0,1,0)==STATUS_OK);
    dm_feedback(8,1); motor_poll(1,1); assert(motor_get(1)->fault==MOTOR_FAULT_DRIVER);
    reset(); both_feedback(0); assert(position(1,1,0,0)==STATUS_OK);
    uint8_t hot[8]={0,100,0,0,0,0,80,0};
    motor_receive(MOTOR_CAN_CHANNEL,0x204+MOTOR_GM_ID,0,hot,8,1);
    motor_poll(1,1); assert(motor_get(0)->fault==MOTOR_FAULT_TEMPERATURE);
    reset(); both_feedback(0); assert(position(1,1,0,0)==STATUS_OK);
    send_result=MOTOR_SEND_BUSY;
    for (unsigned t=1;t<=21;++t) motor_poll(t,1);
    assert(motor_get(0)->fault==MOTOR_FAULT_TX);
}
static void check_tuning_and_status(void)
{
    reset(); uint8_t data[25]={1};
    const float tuning[6]={8,0.2f,0.3f,3,0.4f,10};
    for (unsigned i=0;i<6;++i) put_float(data+1+i*4,tuning[i]);
    assert(command(CMD_MOTOR_TUNE,data,25,0)==STATUS_OK);
    assert(motor_get(0)->tuning.max_output==0.4f);
    both_feedback(0); assert(position(1,1,0,0)==STATUS_OK);
    assert(command(CMD_MOTOR_TUNE,data,25,0)==STATUS_BUSY);
    motor_stop(1,0); put_float(data+17,4);
    assert(command(CMD_MOTOR_TUNE,data,25,0)==STATUS_INVALID);
    proto_packet_t p={0},out={0}; p.type=CMD_MOTOR_STATUS; p.channel=MOTOR_CAN_CHANNEL;
    assert(motor_command(&p,&out,5)==STATUS_OK && out.length==70);
    assert(out.payload[2]==1 && out.payload[34]==2 && proto_get_u32(out.payload+26)==5);
    p.channel=MOTOR_CAN_CHANNEL%3+1; assert(motor_command(&p,&out,5)==STATUS_INVALID);
    /* STOP 在第一次位置指令之前也要发送零电流和达妙失能指令。 */
    reset(); motor_stop(3,0); motor_poll(1,1); assert(frames[1][7]==0xfd);
}

static void check_home(void)
{
    const float tick=6.2831853f/8192;
    float actual=0;
    reset();
    gm_feedback(4096,0,0);
    uint8_t start[13]={1};
    put_float(start+1,0.5f); put_float(start+5,0.4f); put_float(start+9,0.4f);
    assert(command(CMD_MOTOR_HOME,start,sizeof(start),0)==STATUS_OK);
    assert(position(1,0,0,0)==STATUS_BUSY);
    proto_packet_t request={.type=CMD_MOTOR_HOME,.channel=MOTOR_CAN_CHANNEL,.length=1,.payload={1}};
    proto_packet_t result={0};
    uint32_t now;
    for (now=1;now<20000;++now) {
        const motor_state_t *motor=motor_get(MOTOR_GM);
        actual=fminf(0.30f,fmaxf(-0.20f,motor->target));
        uint16_t angle=(uint16_t)lroundf(4096+actual/tick);
        uint16_t effort=(uint16_t)(int16_t)lroundf(motor->output*16384/3);
        uint8_t data[8]={(uint8_t)(angle>>8),(uint8_t)angle,0,0,
            (uint8_t)(effort>>8),(uint8_t)effort,30,0};
        motor_receive(MOTOR_CAN_CHANNEL,0x204+MOTOR_GM_ID,0,data,8,now);
        motor_poll(now,1);
        if (motor->state!=MOTOR_RUNNING) break;
        if (now%100==0) assert(motor_command(&request,&result,now)==STATUS_OK);
    }
    assert(motor_command(&request,&result,now)==STATUS_OK);
    assert(result.length==22 && result.payload[2]==3 && motor_get(MOTOR_GM)->state==MOTOR_STOPPED);
    assert(fabsf(motor_get(MOTOR_GM)->origin-(4096*tick+0.05f))<0.002f);
    assert(motor_command(&request,&result,now+1)==STATUS_OK && result.payload[2]==3);
    assert(command(CMD_MOTOR_HOME,start,sizeof(start),now)==STATUS_OK);
    motor_poll(now+1,0);
    assert(motor_command(&request,&result,now+1)==STATUS_OK);
    assert(result.payload[2]==4 && result.payload[5]==MOTOR_FAULT_HOST);

    reset();
    uint8_t range[9]={1};
    put_float(range+1,8042*tick); put_float(range+5,130*tick);
    gm_feedback(4000,0,0);
    assert(command(CMD_MOTOR_HOME,range,sizeof(range),0)==STATUS_INVALID);
    reset();
    gm_feedback(8190,0,0);
    assert(command(CMD_MOTOR_HOME,range,sizeof(range),0)==STATUS_OK);
    assert(fabsf(motor_get(MOTOR_GM)->position-8*tick)<0.00001f);
    assert(motor_get(MOTOR_GM)->state==MOTOR_STOPPED && motor_get(MOTOR_GM)->output==0);
}

static void check_waist_pi(void)
{
    reset();
    proto_packet_t p={.type=CMD_WAIST,.channel=2,.length=6},out={0};
    uint8_t feedback[8]={1,0x80,0,0x7f,0xf7,255,30,30};
    motor_receive(2,0x11,0,feedback,8,1);
    assert(waist_reference(32768,12.5f,1)==STATUS_OK);
    put_float(p.payload,0.8f);
    assert(motor_command(&p,&out,1)==STATUS_OK);
    const motor_state_t *m=motor_get(2);
    feedback[0]=0x11;
    for (unsigned t=2;t<=220;t++) {
        if (t==21) { feedback[3]=0x85; feedback[4]=0x27; } /* 约 0.40 rad/s */
        motor_receive(2,0x11,0,feedback,8,t);
        motor_poll(t,1);
        assert(fabsf(m->output)<=2.0f);
        if (t==20) assert(m->integral==0);
        if (t==100) assert(m->integral>0.35f && m->output>1.7f);
    }
    assert(m->integral>0.55f && m->integral<0.65f);
    put_float(p.payload,0.001f);
    assert(motor_command(&p,&out,221)==STATUS_OK);
    motor_poll(221,1);
    assert(m->integral<0.05f && m->output<0);
    put_float(p.payload,-0.8f);
    assert(motor_command(&p,&out,222)==STATUS_OK);
    motor_poll(222,1);
    assert(m->integral==0 && m->output==-2.0f);
}

static void check_waist(void)
{
    reset();
    proto_packet_t p={.type=CMD_WAIST,.channel=2,.length=6},out={0};
    uint8_t feedback[8]={1,0x80,0,0x7f,0xf7,255,30,30};
    motor_receive(2,0x11,0,feedback,8,1);
    assert(motor_command(&p,&out,1)==STATUS_MOTOR_FAULT);
    assert(waist_reference(32768,12.5f,1)==STATUS_OK);
    put_float(p.payload,1.58f);
    assert(motor_command(&p,&out,1)==STATUS_INVALID);
    put_float(p.payload,0.1f);
    proto_put_u16(p.payload+4,100);
    assert(motor_command(&p,&out,1)==STATUS_OK && out.length==38);
    motor_poll(2,1);
    assert(identifiers[2]==1 && frames[2][7]==0xfc);
    feedback[0]=0x11;
    for (unsigned t=3;t<=302;t++) {
        motor_receive(2,0x11,0,feedback,8,t);
        motor_poll(t,1);
        if (t==11) assert(motor_get(2)->output>1.10f && motor_get(2)->output<1.18f);
        if (t==51) assert(fabsf(motor_get(2)->target-0.05f)<0.0001f);
        if (t==150) assert(motor_get(2)->state==MOTOR_RUNNING && motor_get(2)->output<=2.0f);
    }
    assert(motor_get(2)->fault==MOTOR_FAULT_HOST && frames[2][7]==0xfd);
    assert(motor_command(&p,&out,303)==STATUS_OK);
    put_float(p.payload,-0.01f);
    proto_put_u16(p.payload+4,0);
    assert(motor_command(&p,&out,303)==STATUS_OK);
    motor_poll(303,1);
    assert(motor_get(2)->output<-1.10f && motor_get(2)->output>-1.18f);
    feedback[1]=0x91;
    motor_receive(2,0x11,0,feedback,8,304);
    motor_poll(304,1);
    assert(motor_get(2)->fault==MOTOR_FAULT_REFERENCE && frames[2][7]==0xfd);
}

int main(void)
{
    check_waist();
    check_waist_pi();
    check_wire_format(); check_feedback_reference(); check_independent_control();
    check_pitch_mit(); check_faults_and_arming(); check_tuning_and_status(); check_home();
    puts("电机控制检查通过：封包、独立闭环、零点恢复、端点寻边及故障停止");
    return 0;
}
