#include "motor.h"
#include <math.h>
#include <string.h>

_Static_assert(MOTOR_CAN_CHANNEL>=1 && MOTOR_CAN_CHANNEL<=3,"电机 CAN 通道必须为 1～3");
_Static_assert(MOTOR_GM_ID>=1 && MOTOR_GM_ID<=7,"GM6020 ID 必须为 1～7");
_Static_assert(MOTOR_DM_ID>=1 && MOTOR_DM_ID<=15,"俯仰 ID 必须为 1～15，以便验证反馈低四位 ID");
_Static_assert(MOTOR_DM_FEEDBACK_ID<=0x7ff && MOTOR_DM_FEEDBACK_ID!=MOTOR_DM_ID &&
               MOTOR_DM_FEEDBACK_ID!=0x204+MOTOR_GM_ID,"电机反馈 ID 不能冲突");
_Static_assert(MOTOR_WAIST_ID!=MOTOR_DM_ID && MOTOR_WAIST_FEEDBACK_ID!=MOTOR_DM_FEEDBACK_ID,
               "腰部和俯仰不能共用 CAN ID");
#define PI_F 3.14159265358979323846f
#define GM_COMMAND_ID (MOTOR_GM_ID<=4 ? 0x1feU : 0x2feU)
static motor_state_t motors[MOTOR_COUNT];
typedef struct {
    float vmax,tmax,low,high;
} mit_profile_t;
static mit_profile_t profile[MOTOR_COUNT];
static bool pitch_local;
static struct {
    float start,goal;
    uint32_t at_ms,duration;
} waist_move;
static motor_send_fn send_frame;
static motor_bus_ready_fn bus_ready;
static motor_cancel_fn cancel_frame;
static uint32_t last_poll_ms,missed_ticks;
static uint32_t tx_busy_since[MOTOR_COUNT];
static uint8_t tx_busy[MOTOR_COUNT];

enum { HOME_IDLE, HOME_SEEK, HOME_RETREAT, HOME_DONE, HOME_ABORTED };
enum { HOME_MANUAL_STOP=1, HOME_MOTOR_FAULT, HOME_TIMEOUT, HOME_TRAVEL, HOME_RANGE, HOME_SPEED };
typedef struct {
    uint8_t phase,reason,recheck,prior_reference;
    int direction;
    uint32_t started_ms,phase_ms,heartbeat_ms,still_ms;
    float start,travel,min_span,limit,still_at,contact,retreat,velocity;
    float edge[2],encoder[2];
} motor_home_t;
static motor_home_t homes[MOTOR_COUNT];

#define HOME_BACKOFF 0.06981317f
#define HOME_REPEAT_TOL 0.01396263f

static uint8_t home_active(const motor_home_t *home)
{
    return home->phase==HOME_SEEK || home->phase==HOME_RETREAT;
}

static float clamp(float value,float limit)
{
    if (value>limit) return limit;
    if (value<-limit) return -limit;
    return value;
}
static float get_float(const uint8_t *data)
{
    uint32_t bits=proto_get_u32(data);
    float value;
    memcpy(&value,&bits,sizeof(value));
    return value;
}
static void put_float(uint8_t *data,float value)
{
    uint32_t bits;
    memcpy(&bits,&value,sizeof(bits));
    proto_put_u32(data,bits);
}

void motor_pack_gm(uint8_t id,float current,uint8_t data[8])
{
    memset(data,0,8);
    int32_t command=(int32_t)(clamp(current,3.0f)*(16384.0f/3.0f));
    uint16_t raw=(uint16_t)(int16_t)command;
    unsigned slot=(id-1U)%4U;
    data[slot*2]=(uint8_t)(raw>>8);
    data[slot*2+1]=(uint8_t)raw;
}

static void pack_torque(float torque,float tmax,uint8_t data[8])
{
    /* 将电机内置 Kp/Kd 置零，位置和速度环只在 H723 上运行，避免重复闭环。 */
    uint16_t p=32767U,v=2047U;
    uint16_t t=(uint16_t)((clamp(torque,tmax)+tmax)*4095.0f/(2.0f*tmax));
    data[0]=(uint8_t)(p>>8); data[1]=(uint8_t)p;
    data[2]=(uint8_t)(v>>4); data[3]=(uint8_t)((v&15U)<<4);
    data[4]=0; data[5]=0; data[6]=(uint8_t)(t>>8); data[7]=(uint8_t)t;
}

void motor_pack_dm(float torque,uint8_t data[8])
{
    pack_torque(torque,MOTOR_DM_T_MAX,data);
}

static void special_dm(uint8_t command,uint8_t data[8])
{
    memset(data,0xff,8);
    data[7]=command;
}

void motor_init(motor_send_fn send,motor_bus_ready_fn ready,motor_cancel_fn cancel)
{
    memset(motors,0,sizeof(motors));
    memset(profile,0,sizeof(profile));
    pitch_local=false;
    profile[MOTOR_DM]=(mit_profile_t){MOTOR_DM_V_MAX,MOTOR_DM_T_MAX,0,0};
    waist_move.duration=0;
    memset(homes,0,sizeof(homes));
    memset(tx_busy,0,sizeof(tx_busy));
    last_poll_ms=missed_ticks=0;
    send_frame=send; bus_ready=ready; cancel_frame=cancel;
    motors[MOTOR_GM].tuning=(motor_tuning_t){12,60.0f*3/16384,30.0f/16384,20,3,12.5f};
    motors[MOTOR_DM].tuning=(motor_tuning_t){20.0f/3.5f,3.5f,0,30,10,12.5f};
}
const motor_state_t *motor_get(unsigned motor) { return motor<MOTOR_COUNT ? &motors[motor] : NULL; }

void motor_stop(uint8_t mask,uint8_t fault)
{
    for (unsigned i=0; i<MOTOR_COUNT; ++i) {
        if (!(mask & (1U<<i))) continue;
        motor_state_t *m=&motors[i];
        if (fault && !m->claimed) continue;
        motor_home_t *home=&homes[i];
        if (home_active(home)) {
            home->phase=HOME_ABORTED;
            home->reason=fault ? HOME_MOTOR_FAULT : HOME_MANUAL_STOP;
            m->reference_valid&=home->prior_reference;
        }
        if (!fault) m->claimed=1;
        m->state=fault ? MOTOR_FAULT : MOTOR_STOPPED;
        m->fault=fault;
        m->output=m->integral=0;
        m->target=m->position;
        tx_busy[i]=0;
        if (cancel_frame) cancel_frame(i);
    }
}
void motor_bus_reset(unsigned channel)
{
    if (channel!=MOTOR_CAN_CHANNEL) return;
    for (unsigned i=0;i<MOTOR_COUNT;++i) {
        if (motors[i].state==MOTOR_STARTING || motors[i].state==MOTOR_RUNNING)
            motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_BUS);
    }
}

uint8_t motor_reserved_id(unsigned channel,uint32_t id)
{
    if (channel!=MOTOR_CAN_CHANNEL) return 0;
    /* 同一条总线不能同时接受上位机原始指令和本地闭环对同一执行器的控制。 */
    return id==0x1feU || id==0x2feU || id==0x1ffU || id==0x2ffU ||
           (id<0x400U && ((id&255U)==MOTOR_DM_ID || (id&255U)==MOTOR_WAIST_ID));
}

static void update_position(motor_state_t *m,float raw,float period,uint32_t now)
{
    if (!m->have_feedback) {
        m->absolute=raw;
        m->origin=raw;
        m->reference_valid=1;
    } else {
        if (now-m->feedback_ms>MOTOR_FEEDBACK_TIMEOUT_MS) {
            /* 单圈反馈在失联期间可能跨过多圈，不能猜测圈数后继续追旧目标。 */
            m->reference_valid=0;
        }
        float delta=raw-m->previous_raw;
        if (delta>period*0.5f) delta-=period;
        if (delta<-period*0.5f) delta+=period;
        m->absolute+=delta;
    }
    m->previous_raw=raw;
    m->position=m->absolute-m->origin;
    m->have_feedback=1;
    m->feedback_ms=now;
}

void motor_receive(unsigned channel,uint32_t id,uint8_t flags,const uint8_t *data,uint8_t length,uint32_t now)
{
    if (channel!=MOTOR_CAN_CHANNEL || flags || length!=8) return;
    if (id==0x204U+MOTOR_GM_ID) {
        uint16_t angle=(uint16_t)((data[0]<<8)|data[1]);
        if (angle>=8192) return;
        motor_state_t *m=&motors[MOTOR_GM];
        update_position(m,angle*(2.0f*PI_F/8192.0f),2.0f*PI_F,now);
        m->velocity=(int16_t)((data[2]<<8)|data[3])*(2.0f*PI_F/60.0f);
        m->effort=(int16_t)((data[4]<<8)|data[5])*(3.0f/16384.0f);
        m->temperature=data[6];
    } else {
        unsigned i;
        if (id==MOTOR_DM_FEEDBACK_ID && (data[0]&15U)==MOTOR_DM_ID) i=MOTOR_DM;
        else if (id==MOTOR_WAIST_FEEDBACK_ID && (data[0]&15U)==MOTOR_WAIST_ID) i=MOTOR_WAIST;
        else return;
        if (!profile[i].tmax) return;
        motor_state_t *m=&motors[i];
        uint16_t p=(uint16_t)((data[1]<<8)|data[2]);
        uint16_t v=(uint16_t)((data[3]<<4)|(data[4]>>4));
        uint16_t t=(uint16_t)(((data[4]&15U)<<8)|data[5]);
        float raw=p*(2.0f*MOTOR_DM_P_MAX/65535.0f)-MOTOR_DM_P_MAX;
        if (i==MOTOR_WAIST) {
            /* 腰部限位按标定的绝对编码角计算，重启时不能把当前位置当成零位。 */
            m->position=raw;
            m->reference_valid=raw>=profile[i].low && raw<=profile[i].high;
            m->have_feedback=1;
            m->feedback_ms=now;
        } else update_position(m,raw,2.0f*MOTOR_DM_P_MAX,now);
        m->velocity=(v*(2.0f/4095.0f)-1)*profile[i].vmax;
        m->effort=(t*(2.0f/4095.0f)-1)*profile[i].tmax;
        m->driver_state=data[0]>>4;
        m->temperature=data[6]>data[7] ? data[6] : data[7];
    }
}

static uint8_t online(const motor_state_t *m,uint32_t now)
{
    return m->have_feedback && now-m->feedback_ms<=MOTOR_FEEDBACK_TIMEOUT_MS;
}

static uint8_t validate_position(unsigned i,float position,uint32_t now)
{
    const motor_state_t *m=&motors[i];
    if (!isfinite(position) || fabsf(position)>m->tuning.max_position) return STATUS_INVALID;
    if (online(m,now) && !m->reference_valid) return STATUS_MOTOR_FAULT;
    if (online(m,now) && m->temperature>=MOTOR_TEMPERATURE_LIMIT) return STATUS_MOTOR_FAULT;
    if (i!=MOTOR_GM && online(m,now) && m->driver_state>1) return STATUS_MOTOR_FAULT;
    if (i==MOTOR_WAIST) {
        if (!online(m,now) || !profile[i].tmax) return STATUS_CLOSED;
        if (position<profile[i].low || position>profile[i].high) return STATUS_INVALID;
    }
    if (i==MOTOR_GM && !online(m,now)) return STATUS_CLOSED;
    return STATUS_OK;
}

static void motor_start(unsigned i,uint32_t now)
{
    motor_state_t *m=&motors[i];
    if (m->state==MOTOR_RUNNING || m->state==MOTOR_STARTING) return;
    m->state=i==MOTOR_GM ? MOTOR_RUNNING : MOTOR_STARTING;
    m->started_ms=now;
    m->claimed=1;
    m->integral=m->output=0;
    m->fault=MOTOR_FAULT_NONE;
    tx_busy[i]=0;
    if (cancel_frame) cancel_frame(i);
}

static void home_set_center(unsigned i,float low,float high)
{
    motor_home_t *home=&homes[i];
    motor_state_t *m=&motors[i];
    float middle=(low+high)*0.5f;
    m->origin+=middle;
    m->position-=middle;
    m->reference_valid=1;
    home->edge[0]=low-middle;
    home->edge[1]=high-middle;
    home->phase=HOME_DONE;
    motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_NONE);
}

static uint8_t home_set_encoder_range(unsigned i,float low,float high)
{
    motor_state_t *m=&motors[i];
    float raw_min=i==MOTOR_GM ? 0.0f : -MOTOR_DM_P_MAX;
    float raw_max=i==MOTOR_GM ? 2*PI_F : MOTOR_DM_P_MAX;
    if (!isfinite(low) || !isfinite(high) || low<raw_min || low>raw_max || high<raw_min || high>raw_max)
        return STATUS_INVALID;
    float period=raw_max-raw_min;
    float span=high-low;
    if (span<0) span+=period;
    if (span<2*HOME_BACKOFF || span>(i==MOTOR_GM ? 3.5f : 1.35f)) return STATUS_INVALID;
    float offset=m->previous_raw-low;
    if (offset<-HOME_REPEAT_TOL) offset+=period;
    if (offset>period-HOME_REPEAT_TOL) offset-=period;
    if (offset>span+HOME_REPEAT_TOL) return STATUS_INVALID;
    homes[i]=(motor_home_t){.encoder={low,high}};
    home_set_center(i,m->position-offset,m->position-offset+span);
    return STATUS_OK;
}

static uint8_t home_command(const proto_packet_t *p,proto_packet_t *out,uint32_t now)
{
    if ((p->length!=1 && p->length!=9 && p->length!=13) || p->payload[0]<1 || p->payload[0]>2)
        return STATUS_INVALID;
    unsigned i=p->payload[0]-1U;
    motor_home_t *home=&homes[i];
    motor_state_t *m=&motors[i];
    if (p->length==1) {
        home->heartbeat_ms=now;
        out->length=22;
        out->payload[2]=home->phase;
        out->payload[3]=home->reason;
        out->payload[4]=home->direction<0 ? 2U : (uint8_t)home->direction;
        out->payload[5]=m->fault;
        put_float(out->payload+6,home->edge[0]);
        put_float(out->payload+10,home->edge[1]);
        put_float(out->payload+14,home->encoder[0]);
        put_float(out->payload+18,home->encoder[1]);
        return STATUS_OK;
    }
    for (unsigned j=0;j<MOTOR_COUNT;++j)
        if (motors[j].state==MOTOR_RUNNING || motors[j].state==MOTOR_STARTING) return STATUS_BUSY;
    if (!bus_ready() || !online(m,now)) return STATUS_CLOSED;
    if (m->temperature>=MOTOR_TEMPERATURE_LIMIT || (i==MOTOR_DM && m->driver_state>1) ||
        fabsf(m->velocity)>0.2f) return STATUS_MOTOR_FAULT;
    if (p->length==9) return home_set_encoder_range(i,get_float(p->payload+1),get_float(p->payload+5));
    float travel=get_float(p->payload+1),limit=get_float(p->payload+5),min_span=get_float(p->payload+9);
    float max_travel=i==MOTOR_GM ? 3.5f : 1.35f;
    float max_effort=i==MOTOR_GM ? 0.6f : 2.1f;
    if (!isfinite(travel) || travel<0.2f || travel>max_travel ||
        !isfinite(limit) || limit<0.1f || limit>max_effort ||
        !isfinite(min_span) || min_span<2*HOME_BACKOFF || min_span>2*travel) return STATUS_INVALID;
    *home=(motor_home_t){.phase=HOME_SEEK,.direction=1,.started_ms=now,.phase_ms=now,
        .heartbeat_ms=now,.start=m->position,.travel=travel,.limit=limit,.min_span=min_span,
        .prior_reference=m->reference_valid};
    /* 寻边以当前姿态为起点。失联前的零点只在寻边成功后替换。 */
    m->reference_valid=1;
    m->target=m->position;
    motor_start(i,now);
    return STATUS_OK;
}

static void status_payload(proto_packet_t *response,uint32_t now,bool waist)
{
    response->length=waist ? 38 : 70;
    for (unsigned i=waist ? MOTOR_WAIST : 0; i<(waist ? MOTOR_COUNT : MOTOR_WAIST); ++i) {
        const motor_state_t *m=&motors[i];
        uint8_t *out=response->payload+2+(waist ? 0 : i*32);
        out[0]=(uint8_t)(i+1); out[1]=m->state; out[2]=m->fault; out[3]=m->temperature;
        if (waist && !m->fault && m->have_feedback) {
            if (!m->reference_valid) out[2]=MOTOR_FAULT_REFERENCE;
            else if (m->driver_state>1) out[2]=MOTOR_FAULT_DRIVER;
            else if (m->temperature>=MOTOR_TEMPERATURE_LIMIT) out[2]=MOTOR_FAULT_TEMPERATURE;
        }
        put_float(out+4,m->position); put_float(out+8,m->velocity); put_float(out+12,m->effort);
        put_float(out+16,m->target); put_float(out+20,m->output);
        proto_put_u32(out+24,m->have_feedback ? now-m->feedback_ms : 0xffffffffU);
        proto_put_u32(out+28,m->tx_failures);
    }
    proto_put_u32(response->payload+response->length-4,missed_ticks);
}

uint8_t motor_command(const proto_packet_t *p,proto_packet_t *out,uint32_t now)
{
    if (p->channel!=MOTOR_CAN_CHANNEL || p->flags) return STATUS_INVALID;
    if (p->type==CMD_MOTOR_STATUS && (!p->length || (p->length==1 && p->payload[0]==4))) {
        status_payload(out,now,p->length!=0);
        return STATUS_OK;
    }
    if (p->type==CMD_MOTOR_HOME) return home_command(p,out,now);
    if (p->type==CMD_MOTOR_POSITION && (p->length==9 || p->length==15)) {
        if (home_active(&homes[0]) || home_active(&homes[1])) return STATUS_BUSY;
        uint8_t mask=p->payload[0];
        if (!mask || mask>7 || ((mask&4)!=0)!=(p->length==15)) return STATUS_INVALID;
        if (!bus_ready()) return STATUS_CLOSED;
        float targets[MOTOR_COUNT]={get_float(p->payload+1),get_float(p->payload+5),0};
        uint16_t duration=0;
        if (mask&4) {
            targets[MOTOR_WAIST]=get_float(p->payload+9);
            duration=proto_get_u16(p->payload+13);
            if (!duration || duration>9999) return STATUS_INVALID;
        }
        for (unsigned i=0; i<MOTOR_COUNT; ++i) {
            if (mask&(1U<<i)) {
                uint8_t status=validate_position(i,targets[i],now);
                if (status) return status;
            }
        }
        for (unsigned i=0; i<MOTOR_COUNT; ++i) {
            if (!(mask&(1U<<i))) continue;
            if (i==MOTOR_WAIST) {
                waist_move.start=motors[i].position;
                waist_move.goal=targets[i];
                waist_move.duration=duration;
                waist_move.at_ms=now;
                motors[i].target=waist_move.start;
            } else motors[i].target=targets[i];
            motor_start(i,now);
        }
        return STATUS_OK;
    }
    if (p->type==CMD_MOTOR_STOP && p->length==1 && p->payload[0]>=1 && p->payload[0]<=7) {
        motor_stop(p->payload[0],MOTOR_FAULT_NONE);
        return STATUS_OK;
    }
    if (p->type==CMD_MOTOR_ZERO && p->length==1 && p->payload[0]>=1 && p->payload[0]<=3) {
        uint8_t mask=p->payload[0];
        for (unsigned i=0; i<MOTOR_COUNT; ++i) {
            if (!(mask&(1U<<i))) continue;
            if (motors[i].state==MOTOR_RUNNING || motors[i].state==MOTOR_STARTING) return STATUS_BUSY;
            if (!online(&motors[i],now)) return STATUS_CLOSED;
        }
        for (unsigned i=0; i<MOTOR_COUNT; ++i) {
            if (!(mask&(1U<<i))) continue;
            motors[i].origin=motors[i].absolute;
            motors[i].position=motors[i].target=0;
            motors[i].reference_valid=1;
        }
        return STATUS_OK;
    }
    if (p->type==CMD_MOTOR_TUNE &&
        ((p->length==25 && p->payload[0]>=1 && p->payload[0]<=2) ||
         (p->length==33 && p->payload[0]==2) || (p->length==41 && p->payload[0]==3))) {
        unsigned i=p->payload[0]-1U;
        motor_state_t *m=&motors[i];
        if (m->state==MOTOR_RUNNING || m->state==MOTOR_STARTING) return STATUS_BUSY;
        float values[6];
        for (unsigned k=0; k<6; ++k) {
            values[k]=get_float(p->payload+1+k*4);
            if (!isfinite(values[k]) || values[k]<0) return STATUS_INVALID;
        }
        mit_profile_t next=profile[i];
        if (p->length>25) {
            next.vmax=get_float(p->payload+25);
            next.tmax=get_float(p->payload+29);
            if (!(next.vmax>0 && next.vmax<=30 && next.tmax>0 && next.tmax<=28)) return STATUS_INVALID;
            if (i==MOTOR_WAIST) {
                next.low=get_float(p->payload+33);
                next.high=get_float(p->payload+37);
                if (!(next.low<next.high && next.low>=-values[5] && next.high<=values[5] &&
                      values[5]<=MOTOR_DM_P_MAX && values[3]<=next.vmax)) return STATUS_INVALID;
            }
        }
        float output_limit=i==MOTOR_GM ? 3.0f : next.tmax;
        if (values[0]>100 || values[1]>100 || values[2]>100 || values[3]<=0 || values[3]>30 ||
            values[4]<=0 || values[4]>output_limit || values[5]<=0 || values[5]>1000) return STATUS_INVALID;
        if (p->length>25) {
            if (i==MOTOR_DM) pitch_local=true;
            profile[i]=next;
            m->have_feedback=m->reference_valid=0;
        }
        m->tuning=(motor_tuning_t){values[0],values[1],values[2],values[3],values[4],values[5]};
        m->integral=0;
        return STATUS_OK;
    }
    return STATUS_INVALID;
}

static float controller(motor_state_t *m,float dt)
{
    float demand=m->tuning.position_kp*(m->target-m->position);
    if (m==&motors[MOTOR_GM]) {
        /* 角度环 D 项使用测速反馈；速度环积分限幅 1500 个 GM 电流指令刻度。 */
        float error=clamp(demand-m->velocity,m->tuning.max_velocity)-m->velocity;
        float integral=clamp(m->integral+m->tuning.velocity_ki*error*dt,1500.0f*3/16384);
        float current=m->tuning.velocity_kp*error+integral;
        if (fabsf(current)<=m->tuning.max_output) m->integral=integral;
        return clamp(current,m->tuning.max_output);
    }
    float velocity=clamp(demand,m->tuning.max_velocity);
    float error=velocity-m->velocity;
    float integral=clamp(m->integral+m->tuning.velocity_ki*error*dt,m->tuning.max_output);
    float value=m->tuning.velocity_kp*error+integral;
    /* 饱和时只允许积分朝解除饱和的方向变化，避免大角度指令积累过多电流。 */
    if (fabsf(value)<=m->tuning.max_output || value*error<0) m->integral=integral;
    return clamp(m->tuning.velocity_kp*error+m->integral,m->tuning.max_output);
}

static void pack_pitch_position(motor_state_t *m,uint8_t data[8])
{
    /* 无积分的串级 P 环可等效成驱动器内的 MIT PD。限速时只送本拍允许的位置误差。 */
    float error=m->target-m->position;
    if (m->tuning.position_kp>0)
        error=clamp(error,m->tuning.max_velocity/m->tuning.position_kp);
    float position=m->previous_raw+error;
    float kd=m->tuning.velocity_kp,kp=kd*m->tuning.position_kp;
    /* MIT 帧没有独立的力矩上限字段。配置限力、积分或超出编码范围时由 H7 执行。 */
    if (m->tuning.velocity_ki!=0 || m->tuning.max_output<MOTOR_DM_T_MAX ||
        fabsf(position)>MOTOR_DM_P_MAX || kp>500.0f || kd>5.0f) {
        motor_pack_dm(m->output,data);
        return;
    }
    motor_pack_dm(0,data);
    uint16_t p=(uint16_t)((position/MOTOR_DM_P_MAX*0.5f+0.5f)*65535.0f);
    uint16_t k=(uint16_t)(kp/500.0f*4095.0f),d=(uint16_t)(kd/5.0f*4095.0f);
    data[0]=(uint8_t)(p>>8); data[1]=(uint8_t)p;
    data[3]|=(uint8_t)(k>>8); data[4]=(uint8_t)k;
    data[5]=(uint8_t)(d>>4); data[6]|=(uint8_t)((d&15U)<<4);
}

static void home_abort(unsigned i,uint8_t reason)
{
    motor_home_t *home=&homes[i];
    home->phase=HOME_ABORTED;
    home->reason=reason;
    motors[i].reference_valid&=home->prior_reference;
    motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_NONE);
}

static void home_step(unsigned i,uint32_t now,float dt)
{
    motor_home_t *home=&homes[i];
    motor_state_t *m=&motors[i];
    if (now-home->heartbeat_ms>1000U || now-home->started_ms>120000U ||
        (home->phase==HOME_RETREAT && now-home->phase_ms>4500U)) {
        home_abort(i,HOME_TIMEOUT);
        return;
    }
    if (fabsf(m->position-home->start)>home->travel+HOME_REPEAT_TOL) {
        home_abort(i,HOME_TRAVEL);
        return;
    }
    /* GM6020 通报整数 rpm。滤掉单帧跳变，同时保留对持续超速的停止判断。 */
    home->velocity+=(m->velocity-home->velocity)*fminf(dt*35.0f,1.0f);
    if (fabsf(home->velocity)>0.65f || fabsf(m->velocity)>1.5f) {
        home_abort(i,HOME_SPEED);
        return;
    }

    float rate=i==MOTOR_GM ? 0.08726646f : 0.13962634f;
    float kp=i==MOTOR_GM ? 9.0f : 20.0f;
    float kd=i==MOTOR_GM ? 0.8f : 3.5f;
    float contact_limit=home->limit;
    /* 偏航两端的触边推力相同。俯仰向下时重力已助推，只限制主动向下的力矩。 */
    if (i==MOTOR_DM && home->direction>0 && contact_limit>0.4f) contact_limit=0.4f;
    bool seek=home->phase==HOME_SEEK;
    if (seek) {
        float direction=(float)home->direction;
        if (direction*m->output>=0.70f*contact_limit &&
            direction*m->effort>=0.50f*contact_limit && fabsf(home->velocity)<0.14f) {
            if (!home->still_ms || fabsf(m->position-home->still_at)>0.00436332f) {
                home->still_ms=now;
                home->still_at=m->position;
            }
            if (now-home->still_ms>=260U) {
                if (home->recheck) {
                    if (fabsf(m->position-home->contact)>HOME_REPEAT_TOL) {
                        home_abort(i,HOME_RANGE);
                        return;
                    }
                    unsigned edge=home->direction>0 ? 1U : 0U;
                    home->edge[edge]=m->position;
                    home->encoder[edge]=m->previous_raw;
                } else {
                    home->contact=m->position;
                }
                home->retreat=m->position-direction*HOME_BACKOFF;
                home->phase=HOME_RETREAT;
                home->phase_ms=now;
                m->target=m->position;
                seek=false;
            }
        } else {
            home->still_ms=0;
        }
        if (seek && direction*(m->position-home->start)>=home->travel) {
            home_abort(i,HOME_TRAVEL);
            return;
        }
    } else if (fabsf(home->retreat-m->position)<0.00872665f && fabsf(home->velocity)<0.14f) {
        if (home->recheck && home->direction<0) {
            float low=home->edge[0],high=home->edge[1];
            if (high-low<home->min_span || home->start<low-HOME_REPEAT_TOL || home->start>high+HOME_REPEAT_TOL) {
                home_abort(i,HOME_RANGE);
                return;
            }
            home_set_center(i,low,high);
            return;
        }
        if (home->recheck) home->direction=-1;
        home->recheck=!home->recheck;
        home->phase=HOME_SEEK;
        home->phase_ms=now;
        home->still_ms=0;
        m->target=m->position;
        seek=true;
        contact_limit=home->limit;
        if (i==MOTOR_DM && home->direction>0 && contact_limit>0.4f) contact_limit=0.4f;
    }
    float goal=seek ? home->start+home->direction*home->travel : home->retreat;
    float step=clamp(goal-m->target,rate*dt);
    m->target=m->position+clamp(m->target+step-m->position,0.12f);
    /* 俯仰回退只有 4°，短行程也需要足够的力矩克服头部自重。 */
    if (!seek && i==MOTOR_DM) kp=40.0f;
    float output=kp*(m->target-m->position)-kd*home->velocity;
    float speed_limit=rate*1.75f;
    if (home->velocity>speed_limit) output=fminf(output,-2.0f*kd*(home->velocity-speed_limit));
    else if (home->velocity<-speed_limit) output=fmaxf(output,-2.0f*kd*(home->velocity+speed_limit));
    m->output=clamp(output,home->limit);
    if (seek && home->direction*m->output>contact_limit) m->output=home->direction*contact_limit;
}

void motor_poll(uint32_t now,uint8_t session_active)
{
    uint32_t elapsed=now-last_poll_ms;
    if (elapsed<MOTOR_CONTROL_PERIOD_MS) return;
    last_poll_ms=now;
    if (elapsed>1) missed_ticks+=elapsed-1U;
    for (unsigned i=0; i<MOTOR_COUNT; ++i) {
        motor_state_t *m=&motors[i];
        if (!m->claimed) continue;
        if (m->state==MOTOR_STARTING || m->state==MOTOR_RUNNING) {
            if (!session_active) motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_HOST);
            else if (!bus_ready()) motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_BUS);
            else if (elapsed>10) motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_TIMING);
            else if (online(m,now) && !m->reference_valid) motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_REFERENCE);
            else if (online(m,now) && m->temperature>=MOTOR_TEMPERATURE_LIMIT) motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_TEMPERATURE);
            else if (i!=MOTOR_GM && online(m,now) && m->driver_state>1) motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_DRIVER);
            else if (m->state==MOTOR_RUNNING && (!online(m,now) || (i!=MOTOR_GM && m->driver_state!=1)))
                motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_FEEDBACK);
            else if (m->state==MOTOR_STARTING && now-m->started_ms>MOTOR_ARM_TIMEOUT_MS)
                motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_FEEDBACK);
            else if (m->state==MOTOR_STARTING && online(m,now) && m->driver_state==1) {
                m->state=MOTOR_RUNNING;
                if (i==MOTOR_WAIST) {
                    waist_move.at_ms=now;
                    waist_move.start=m->position;
                }
            }
        }
        uint8_t homing=home_active(&homes[i]);
        if (homing && m->state==MOTOR_RUNNING) home_step(i,now,elapsed*0.001f);
        uint8_t data[8],urgent=0;
        if (m->state==MOTOR_RUNNING) {
            if (i==MOTOR_WAIST && waist_move.duration) {
                float t=fminf(1,(float)(now-waist_move.at_ms)/waist_move.duration);
                m->target=waist_move.start+(waist_move.goal-waist_move.start)*t*t*(3-2*t);
                if (t>=1) waist_move.duration=0;
            }
            if (!homing) m->output=controller(m,elapsed*0.001f);
            if (i==MOTOR_GM) motor_pack_gm(MOTOR_GM_ID,m->output,data);
            else if (i==MOTOR_DM && !homing && !pitch_local) pack_pitch_position(m,data);
            else pack_torque(m->output,profile[i].tmax,data);
        } else {
            m->output=m->integral=0;
            if (i==MOTOR_GM) motor_pack_gm(MOTOR_GM_ID,0,data);
            else special_dm(m->state==MOTOR_STARTING ? 0xfc : 0xfd,data);
            urgent=1;
        }
        uint8_t result=send_frame(i,i==MOTOR_GM ? GM_COMMAND_ID : (i==MOTOR_WAIST ? MOTOR_WAIST_ID : MOTOR_DM_ID),data,urgent);
        if (result==MOTOR_SEND_OK) tx_busy[i]=0;
        else {
            ++m->tx_failures;
            if (!tx_busy[i]) { tx_busy[i]=1; tx_busy_since[i]=now; }
            if (now-tx_busy_since[i]>=20 && (m->state==MOTOR_RUNNING || m->state==MOTOR_STARTING))
                motor_stop((uint8_t)(1U<<i),MOTOR_FAULT_TX);
        }
    }
}
